//! `garenne stats`:本体の記録(時刻つきの追記)から、期間ごとの数字を出す。週ごとの数字は `<データの置き場>/stats.jsonl` に
//! 1行ずつ残す(定点観測)。
//!
//! 記録は読むだけ。題・本文・コマンドの引数・人の書いたものは、数字の側に写さない(コマンドは種類まで)。読めない行は飛ばす。

use crate::flow::{Flow, FlowEvent, Next, RunResult};
use crate::queue::length;
use crate::store::{append_json, read_repaired};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// 集計のしかたの版。数え方を変えたら上げる(前の週の行と、そのまま比べてよいかが分かるように)
const VERSION: u32 = 1;

const DAY: u64 = 24 * 3_600_000;

/// 空き具合の数字の名前
const LOAD: &str = "5分の負荷";
const FREE: &str = "空きメモリ(%)";
const SWAP: &str = "スワップ(GB)";
const LEADS: &str = "作業中のタスクリード";
const WAITING: &str = "待っている重い処理";

/// かかった長さの並び
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub count: usize,
    pub median_ms: u64,
    pub total_ms: u64,
}

impl Span {
    fn of(mut all: Vec<u64>) -> Span {
        all.sort_unstable();
        let mid = all.len() / 2;
        let median_ms = match all.len() {
            0 => 0,
            // 偶数なら、真ん中の2つの平均
            n if n % 2 == 0 => (all[mid - 1] + all[mid]) / 2,
            _ => all[mid],
        };
        Span { count: all.len(), median_ms, total_ms: all.iter().sum() }
    }
}

/// 列で流したコマンドの、種類ごとの数字
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub light: bool,
    /// 流した長さ
    pub ran: Span,
    /// 流し始めるまでに待った長さ
    pub waited: Span,
    /// 終わり方の分かった回数と、そのうち落ちた回数
    pub known: usize,
    pub failed: usize,
    /// 順番が来る前にやめた回数
    pub left: usize,
    /// 重いものと並べて流した回数と、そのうち長引いた回数
    #[serde(default)]
    pub aside: usize,
    #[serde(default)]
    pub aside_long: usize,
}

/// 動かして確かめる段の内訳
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Verify {
    /// 終わり方ごとの段の長さ(列で待った長さも入る)
    pub passed: Span,
    pub failed: Span,
    /// 通ったとも落ちたとも言えずに終わったもの
    pub void: Span,
    /// 内訳の分かった回数と、その合計
    pub runs: usize,
    pub spent: crate::spent::Spent,
}

/// ワークフローの段ごとの数字
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    /// 段の長さ(列で待った長さも入る)
    pub ran: Span,
    pub failed: usize,
    /// 落ちて、前の段に戻った回数
    pub returned: usize,
    /// 人が「このまま進める」と決めた回数
    pub waived: usize,
    /// 使ったトークンの数(分かった分だけの合計)
    pub tokens: u64,
}

/// モデルごとの数字。作る段と、見る段(レビュー・動かして確かめる)は分ける
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub agent: String,
    /// CLI の既定のものか、分からなければ無し
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// どのモデルかの記録が無い(人がシェルで立てたもの・続きから立て直したもの・前の版が立てたもの)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
    /// 見る段か
    pub checks: bool,
    /// 段の長さ(人や列を待った長さも入る)
    pub ran: Span,
    /// 作る段なら、後ろの段で落ちて直しに戻った回数。見る段なら、答えを使えなかった回数
    pub redone: usize,
    /// 採用した重い指摘の数。作る段なら受けた数、見る段なら出した数
    pub findings: usize,
    /// 使ったトークンの数(分かった分だけ。作る段では分からない)
    pub tokens: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Numbers {
    /// 合計の長いものから
    pub commands: Vec<Command>,
    /// 重いものとして頼まれたもののうち、1分以内に終わったものと、それより長かったものの、待った長さ
    #[serde(default)]
    pub short_waited: Span,
    #[serde(default)]
    pub long_waited: Span,
    /// 流す長さの見込みが付いていたものの、実際との差と、そのうち2倍より大きく外れた回数(10秒までの差は数えない)
    #[serde(default)]
    pub guess_off: Span,
    #[serde(default)]
    pub guess_missed: usize,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub models: Vec<Model>,
    #[serde(default)]
    pub verify: Verify,
    /// チケットを書いてから、はじめて渡すまで
    pub ticket_given: Span,
    /// 渡してから済むまで
    pub ticket_done: Span,
    /// PR を結び付けてから、マージされたと本体が見るまで
    pub pr_merged: Span,
    /// 人に聞いた数と、答えが出るまでの長さ
    pub asked: usize,
    pub answered: Span,
    /// 許しを聞いた数。聞いた理由(任せる範囲の表の決まりの名前)ごと。理由が2つあれば、両方に数える
    #[serde(default)]
    pub permits: BTreeMap<String, usize>,
    /// そのうち、人へのレビュー依頼の数と、答えの数(うち、直してほしいと言われた数)・欠けがあって断った数
    #[serde(default)]
    pub reviews: usize,
    #[serde(default)]
    pub reviews_answered: usize,
    #[serde(default)]
    pub reviews_fix: usize,
    #[serde(default)]
    pub reviews_refused: usize,
    /// 窓口を起こした回数
    pub woke: usize,
    /// 窓口の返事が、決まった形を通さずに許しを聞いていないかを見た結果ごとの数
    #[serde(default)]
    pub ask_stops: BTreeMap<String, usize>,
    /// 副エージェントが立ってから終わるまで(終わり方の分かったものだけ)と、そのうち止められた・失敗した数
    #[serde(default)]
    pub subagents: Span,
    #[serde(default)]
    pub subagents_cut: usize,
    /// Claude と Codex の枠を使った割合
    #[serde(default)]
    pub usage: Vec<crate::usage::Spent>,
    /// 週の枠が余りそうなときだけ始める routine
    #[serde(default)]
    pub spare: SpareRuns,
    /// 新しいリードを始めた・見送ったときと、そのときの空き具合
    #[serde(default)]
    pub starts: Starts,
    /// リードの待ち
    #[serde(default)]
    pub waits: Waits,
}

/// リードが手を止めていた時間と、待っていたもの
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Waits {
    /// 期間に書かれた行の数(0 なら、測っていない)
    pub lines: usize,
    /// 手を止めていた時間の合計(タスクごとに足す)
    pub total_ms: u64,
    /// 待っていたものごとの時間(同じときに2つ以上を待っていれば、どれにも入る)
    pub on: BTreeMap<crate::waits::On, u64>,
    /// 渡せるチケットが、同じリポジトリにあった時間と、ほかのリポジトリにだけあった時間
    pub next: BTreeMap<crate::waits::Next, u64>,
    /// CI が通ってから、マージされたと本体が見るまで
    pub merge: Span,
}

/// 新しいリードを始めた・見送った数と、決まった間ごとに見た空き具合
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Starts {
    pub started: usize,
    /// そのうち、余裕が無くても人が始めたか、人が自分で立てたもの
    pub by_human: usize,
    pub passed: usize,
    /// `started` と `passed` のうち、待っているリードが自分のもう1つのタスクとして始めたもの(`ticket take`)
    #[serde(default)]
    pub taken: usize,
    #[serde(default)]
    pub taken_passed: usize,
    /// そうして始めたタスクが列に入れた重い処理の、待った長さ(期間の前に始めたものも。列を長くしていないかを見る)
    #[serde(default)]
    pub taken_heavy: Span,
    /// 見送ったわけ(1回に2つ以上のこともある)
    pub passed_for: BTreeMap<crate::room::Kind, usize>,
    /// 見た回数と、そのうち余裕のあった回数、余裕が無かったわけ(1回に2つ以上のこともある)
    pub looked: usize,
    pub open: usize,
    pub lacks: BTreeMap<crate::room::Kind, usize>,
    /// 見た数字の、真ん中と、余裕の無いほうの端(名前ごと)
    pub seen: BTreeMap<String, (f64, f64)>,
}

/// 週の枠が余りそうなときだけ始める routine の数字
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct SpareRuns {
    /// 始めた回数
    pub started: usize,
    /// 枠を見たうえで、見送った回数
    pub passed: usize,
    /// 済んだ・取りやめた回数
    pub closed: usize,
    /// PR がマージまで行ったチケットの数(はじめのマージの時刻で数える)
    pub merged: usize,
    /// 期間に終わったものが開いていたあいだに、週の枠が増えた割合(ほかの仕事が使った分も混ざる)
    pub used: BTreeMap<String, u32>,
}

/// ある期間(`from_ms` から `to_ms` の手前まで)の数字
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Period {
    pub v: u32,
    pub from_ms: u64,
    pub to_ms: u64,
    #[serde(flatten)]
    pub numbers: Numbers,
}

/// コマンドの種類:プログラムの名前と、決まったものだけは続く語。引数は写さない(秘密が入りうるので)
pub fn kind(cmd: &str) -> String {
    /// 続く語も種類のうちに入るもの
    const SUB: [&str; 12] =
        ["cargo", "nix", "npm", "pnpm", "yarn", "go", "swift", "git", "gh", "just", "make", "garenne"];
    let mut words = cmd.split_whitespace().peekable();
    // 頭の変数の指定は、値ごと捨てる
    while words.next_if(|w| w.contains('=')).is_some() {}
    let Some(first) = words.next() else { return "-".into() };
    let plain = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    let name = first.rsplit('/').next().unwrap_or(first);
    if !plain(name) {
        return "(ほか)".into();
    }
    // 包むだけのものは、中身で呼ぶ
    if name == "nix" && matches!(words.peek(), Some(&("develop" | "shell"))) {
        let rest: Vec<&str> = words.clone().skip_while(|w| !matches!(*w, "-c" | "--command")).skip(1).collect();
        if !rest.is_empty() {
            return kind(&rest.join(" "));
        }
    }
    let take = match (name, words.peek()) {
        ("nix", Some(&"flake")) | ("npm" | "pnpm" | "yarn", Some(&"run")) => 2,
        (n, _) if SUB.contains(&n) => 1,
        _ => 0,
    };
    let sub = words.take(take).take_while(|w| plain(w) && !w.starts_with(['-', '.']));
    [name].into_iter().chain(sub).collect::<Vec<_>>().join(" ")
}

/// 無ければ空。読めなければ、空とはみなさない
fn bytes(p: &Path) -> Result<Vec<u8>> {
    match std::fs::read(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        got => got.with_context(|| format!("{} が読めない", p.display())),
    }
}

/// 記録の行。途中まで書かれた最後の行や、読めない行は飛ばす
fn lines(p: &Path) -> Result<Vec<Value>> {
    Ok(bytes(p)?.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect())
}

/// 記録の全部
pub struct Records {
    queue: Vec<Value>,
    tickets: Vec<Value>,
    questions: Vec<Value>,
    subagents: Vec<Value>,
    usage: Vec<crate::usage::Line>,
    routines: Vec<Value>,
    starts: Vec<crate::room::Line>,
    waits: Vec<crate::waits::Line>,
    ask_stops: Vec<Value>,
    /// セッションごとの、実際に使ったモデル
    models: crate::session::Models,
    /// タスクごと(ID と記録)
    tasks: Vec<(String, Vec<Value>)>,
}

/// 人が途中で止めたものは、流した長さも終わり方も当てにならない(失敗とも、短く済んだとも数えない)。待った長さだけを残す
fn without_stopped(mut e: Value) -> Value {
    if e["stopped"] == true {
        for k in ["ran_ms", "exit", "signal"] {
            e[k] = Value::Null;
        }
    }
    e
}

impl Records {
    pub fn load(data: &Path) -> Result<Records> {
        let mut tasks = Vec::new();
        match std::fs::read_dir(data.join("tasks")) {
            Ok(dir) => {
                for d in dir {
                    // フォルダに紛れたもの(.DS_Store など)は見ない。1つ読めなくても、ほかは数える
                    let d = d?;
                    let name = d.file_name();
                    let Some(id) = name.to_str().filter(|n| crate::task::valid_task_id(n)) else { continue };
                    match lines(&d.path().join("events.jsonl")) {
                        Ok(l) => tasks.push((id.to_string(), l)),
                        Err(e) => eprintln!("garenne: 数字に入れない: {e:#}"),
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("タスクの記録が読めない"),
        }
        let read = |name: &str| lines(&data.join(name));
        Ok(Records {
            queue: read("queue.jsonl")?.into_iter().map(without_stopped).collect(),
            tickets: read("tickets.jsonl")?,
            ask_stops: read(crate::ask_stop::FILE)?,
            questions: read("questions.jsonl")?,
            subagents: read("subagents.jsonl")?,
            usage: read("usage.jsonl")?.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
            routines: read("routines.jsonl")?,
            starts: read("starts.jsonl")?.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
            waits: read("waits.jsonl")?.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
            models: crate::session::models(&bytes(&data.join("sessions.jsonl"))?),
            tasks,
        })
    }

    /// セッション `id` が `at` に使っていたモデル。その起動でまだ届いていなければ(最初のターンの途中)、`later` なら、
    /// 始め直す前に届いたもの
    fn ran(&self, id: &str, at: u64, later: bool) -> Option<String> {
        let (_, l) = self.models.get(id)?;
        let (before, after) = l.split_at(l.partition_point(|(t, _)| *t <= at));
        let told = before.last().and_then(|(_, m)| m.clone());
        told.or_else(|| after.first().filter(|_| later).and_then(|(_, m)| m.clone()))
    }

    /// 期間の数字。長さのあるものは、終わった時刻で期間に入れる
    pub fn period(&self, from_ms: u64, to_ms: u64) -> Period {
        let within = |at: u64| (from_ms..to_ms).contains(&at);
        let mut n = Numbers { commands: self.commands(&within), steps: self.steps(&within), ..Default::default() };
        (n.short_waited, n.long_waited) = self.heavy_waits(&within);
        self.guesses(&within, &mut n);
        n.models = self.models(&within);
        n.verify = self.verify(&within);
        self.tickets(&within, &mut n);
        self.questions(&within, &mut n);
        n.pr_merged = self.prs(&within);
        self.subagents(&within, &mut n);
        n.usage = crate::usage::spent(&self.usage, within);
        n.spare = self.spare(&within);
        n.starts = self.starts(&within);
        n.waits = self.waits(from_ms, to_ms);
        for e in self.ask_stops.iter().filter(|e| within(at(e))) {
            *n.ask_stops.entry(e["did"].as_str().unwrap_or("?").into()).or_default() += 1;
        }
        Period { v: VERSION, from_ms, to_ms, numbers: n }
    }

    fn guesses(&self, within: &impl Fn(u64) -> bool, n: &mut Numbers) {
        let mut off = Vec::new();
        for e in self.queue.iter().filter(|e| within(at(e)) && e["t"] == "ended") {
            let (Some(guess), Some(ran)) = (e["guess_ms"].as_u64(), e["ran_ms"].as_u64()) else { continue };
            let by = guess.abs_diff(ran);
            n.guess_missed += (by > 10_000 && guess.max(ran) > 2 * guess.min(ran)) as usize;
            off.push(by);
        }
        n.guess_off = Span::of(off);
    }

    /// 重いものとして頼まれたものの、待った長さ。前の記録とも比べられるように、並べて流したかでなく、かかった長さで分ける
    fn heavy_waits(&self, within: &impl Fn(u64) -> bool) -> (Span, Span) {
        let (mut short, mut long) = (Vec::new(), Vec::new());
        for e in self.queue.iter().filter(|e| within(at(e)) && e["t"] == "ended" && e["weight"] == "heavy") {
            let (Some(waited), Some(ran)) = (e["waited_ms"].as_u64(), e["ran_ms"].as_u64()) else { continue };
            if ran <= crate::queue::SHORT_MS { short.push(waited) } else { long.push(waited) }
        }
        (Span::of(short), Span::of(long))
    }

    fn commands(&self, within: &impl Fn(u64) -> bool) -> Vec<Command> {
        #[derive(Default)]
        struct Sum {
            ran: Vec<u64>,
            waited: Vec<u64>,
            c: Command,
        }
        let mut all: BTreeMap<(String, bool), Sum> = BTreeMap::new();
        for e in self.queue.iter().filter(|e| within(at(e))) {
            let (ended, left) = (e["t"] == "ended", e["t"] == "left");
            if !ended && !left {
                continue;
            }
            let key = (kind(e["cmd"].as_str().unwrap_or("")), e["weight"] == "light");
            let s = all.entry(key).or_default();
            s.waited.extend(e["waited_ms"].as_u64());
            if left {
                s.c.left += 1;
                continue;
            }
            s.ran.extend(e["ran_ms"].as_u64());
            if e["aside"] == true {
                s.c.aside += 1;
                s.c.aside_long += e["ran_ms"].as_u64().is_some_and(|ms| ms > crate::queue::SHORT_MS) as usize;
            }
            let (exit, signal) = (e["exit"].as_i64(), e["signal"].as_i64());
            s.c.known += (exit.is_some() || signal.is_some()) as usize;
            s.c.failed += (exit.is_some_and(|c| c != 0) || signal.is_some()) as usize;
        }
        let mut out: Vec<Command> = all
            .into_iter()
            .map(|((name, light), s)| Command { name, light, ran: Span::of(s.ran), waited: Span::of(s.waited), ..s.c })
            .collect();
        out.sort_by_key(|c| std::cmp::Reverse(c.ran.total_ms));
        out
    }

    fn steps(&self, within: &impl Fn(u64) -> bool) -> Vec<Step> {
        let mut all: BTreeMap<String, (Vec<u64>, Step)> = BTreeMap::new();
        for (_, task) in &self.tasks {
            let mut flow: Option<Flow> = None;
            let mut runs = Vec::new();
            for (at_ms, ev) in flow_events(task) {
                if matches!(ev, FlowEvent::Started { .. }) {
                    runs.extend(flow.iter_mut().flat_map(|f| std::mem::take(&mut f.runs)));
                }
                // 落ちたかは、終わったときか、指摘を判定したときに決まる(判定は、レビューが終わった次の週のこともある)
                let back = match &ev {
                    FlowEvent::Ended { next, .. } | FlowEvent::Judged { next, .. } => {
                        Some(matches!(next, Next::Step { .. }))
                    }
                    _ => None,
                };
                crate::flow::apply(&mut flow, at_ms, ev);
                if let Some(back) = back.filter(|_| within(at_ms))
                    && let Some(r) = flow.as_ref().and_then(|f| f.runs.last())
                    && r.result == Some(RunResult::Failed)
                {
                    let s = &mut all.entry(r.step.clone()).or_default().1;
                    s.failed += 1;
                    s.returned += back as usize;
                }
            }
            runs.extend(flow.into_iter().flat_map(|f| f.runs));
            for r in runs {
                let Some(ended) = r.ended_ms.filter(|e| within(*e)) else { continue };
                let (ran, s) = all.entry(r.step).or_default();
                match r.result {
                    Some(RunResult::Waived) => s.waived += 1,
                    // 流していないか、いつ止まったか分からない(次に流したときに、止まっていたと分かる)
                    Some(RunResult::Skipped | RunResult::Interrupted) => {}
                    _ => ran.push(ended.saturating_sub(r.started_ms)),
                }
                let used = r.review.and_then(|r| r.usage).or(r.verify.and_then(|v| v.usage));
                s.tokens += used.map_or(0, |u| u.total);
            }
        }
        let mut out: Vec<Step> =
            all.into_iter().map(|(name, (ran, s))| Step { name, ran: Span::of(ran), ..s }).collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.ran.total_ms));
        out
    }

    /// だれが進めたかの分かる段だけを数える。どれも、決まった時刻で期間に入れる(直しに戻った・指摘を採用したのは、判定したとき)
    fn models(&self, within: &impl Fn(u64) -> bool) -> Vec<Model> {
        // エージェント・モデル・モデルの記録が無いか・見る段か
        type Key = (&'static str, Option<String>, bool, bool);
        #[derive(Default)]
        struct Sum {
            ran: Vec<u64>,
            m: Model,
        }
        let key = |r: &crate::flow::StepRun| -> Option<Key> {
            let Some(m) = r.made.as_ref() else {
                // 進めたものを残す前の版でも、見る段の結果には、エージェントとモデルが入っている
                let (agent, model) = match (&r.review, &r.verify) {
                    (Some(v), _) => (v.agent, &v.model),
                    (_, Some(v)) => (v.agent, &v.model),
                    _ => return None,
                };
                return Some((agent.name(), model.clone(), false, true));
            };
            // 見る段では、どのモデルになったかが、結果のほうにだけ入っていることがある
            let seen = r.ran().cloned();
            // エージェントの段は、進めたセッションの記録にある(段の記録は、最初のターンが終わる前に書かれることがある)
            // 段の記録にバージョン付きの ID があれば、あとから届いたもの(始め直して替えたのかもしれない)より、そちらを使う
            let own = m.pick.as_ref().and_then(|p| p.real());
            let later = own.is_none_or(|m| crate::models::is_family(m));
            let of = |id: &String| self.ran(id, r.ended_ms.unwrap_or(u64::MAX), later);
            let seen = seen.or_else(|| m.session.as_ref().and_then(of));
            // 選んだものの記録が無くても、実際のモデルが届いていれば、分かっているものとして数える
            let unknown = m.pick.is_none() && seen.is_none();
            Some((m.agent.name(), seen.or_else(|| own.cloned()), unknown, m.session.is_none()))
        };
        let mut all: BTreeMap<Key, Sum> = BTreeMap::new();
        for (_, task) in &self.tasks {
            let mut flow: Option<Flow> = None;
            for (at_ms, ev) in flow_events(task) {
                let (n, back, ended, judged) = match &ev {
                    FlowEvent::Ended { n, next, .. } => (*n, matches!(next, Next::Step { .. }), true, false),
                    FlowEvent::Reviewed { n, .. } => (*n, false, true, false),
                    FlowEvent::Judged { n, next, .. } => (*n, matches!(next, Next::Step { .. }), false, true),
                    _ => (0, false, false, false),
                };
                crate::flow::apply(&mut flow, at_ms, ev);
                let Some(f) = flow.as_ref().filter(|_| within(at_ms)) else { continue };
                let making = |r: &&crate::flow::StepRun| key(r).is_some_and(|k| !k.3);
                let Some(at) = f.runs.iter().position(|r| r.n == n).filter(|_| ended || judged) else { continue };
                let r = &f.runs[at];
                // いま見られている変更を作ったもの
                // 担当の記録が無いものが、そのあとに作っていれば、分からない。段の外で直したもの(中身が違う)も
                let made = |r: &&crate::flow::StepRun| f.runs.iter().any(|o| o.step == r.step && making(&o));
                let last = f.runs[..at].iter().rfind(made).filter(|m| m.head == r.head);
                // 中身を変えずに終えた段は、作ったのではない
                let first = |m: &crate::flow::StepRun| f.runs[..at].iter().filter(made).find(|o| o.head == m.head);
                let maker = last.and_then(first).and_then(key);
                if let Some(k) = maker.clone().filter(|_| back && r.result == Some(RunResult::Failed)) {
                    all.entry(k).or_default().m.redone += 1;
                }
                if judged {
                    let heavy = r.review.as_ref().map_or(0, |v| v.accepted_important().count());
                    for k in [maker, key(r)].into_iter().flatten().filter(|_| heavy > 0) {
                        all.entry(k).or_default().m.findings += heavy;
                    }
                }
                // 順番を待つあいだに中身が変わった、などで、流さずに終えた
                let unstarted = r.result == Some(RunResult::Void) && r.output.is_none() && r.verify.is_none();
                let ran = ended && r.result != Some(RunResult::Skipped) && !unstarted;
                let Some(k) = key(r).filter(|_| ran) else { continue };
                let checks = k.3;
                let sum = all.entry(k).or_default();
                sum.m.redone += (checks && r.result == Some(RunResult::Void)) as usize;
                sum.ran.push(at_ms.saturating_sub(r.started_ms));
                let used = r.review.as_ref().map(|r| &r.usage).or(r.verify.as_ref().map(|v| &v.usage));
                sum.m.tokens += used.and_then(Option::as_ref).map_or(0, |u| u.total);
            }
        }
        let of = |((agent, model, unknown, checks), sum): (Key, Sum)| Model {
            agent: agent.into(),
            model,
            unknown,
            checks,
            ran: Span::of(sum.ran),
            ..sum.m
        };
        all.into_iter().map(of).collect()
    }

    fn verify(&self, within: &impl Fn(u64) -> bool) -> Verify {
        let mut n = Verify::default();
        let (mut passed, mut failed, mut void) = (Vec::new(), Vec::new(), Vec::new());
        for (_, task) in &self.tasks {
            let mut flow: Option<Flow> = None;
            for (at_ms, ev) in flow_events(task) {
                if let FlowEvent::Spent { spent: s, .. } = &ev
                    && within(at_ms)
                {
                    n.runs += 1;
                    n.spent.total_ms += s.total_ms;
                    n.spent.thinking_ms += s.thinking_ms;
                    n.spent.repeated_ms += s.repeated_ms;
                    for (k, ms) in &s.tools {
                        *n.spent.tools.entry(k.clone()).or_default() += ms;
                    }
                }
                let ended = matches!(ev, FlowEvent::Ended { .. });
                crate::flow::apply(&mut flow, at_ms, ev);
                let Some(f) = flow.as_ref().filter(|_| ended && within(at_ms)) else { continue };
                let Some(r) = f.runs.last().filter(|r| r.verify.is_some() || f.verifies(&r.step)) else { continue };
                let all = match r.result {
                    Some(RunResult::Passed) => &mut passed,
                    Some(RunResult::Failed) => &mut failed,
                    Some(RunResult::Void) => &mut void,
                    _ => continue,
                };
                all.push(at_ms.saturating_sub(r.started_ms));
            }
        }
        (n.passed, n.failed, n.void) = (Span::of(passed), Span::of(failed), Span::of(void));
        n
    }

    fn tickets(&self, within: &impl Fn(u64) -> bool, n: &mut Numbers) {
        let mut created: BTreeMap<&str, u64> = BTreeMap::new();
        let mut given: BTreeMap<&str, u64> = BTreeMap::new();
        let (mut to_give, mut to_do) = (Vec::new(), Vec::new());
        for e in &self.tickets {
            let at = at(e);
            match e["t"].as_str() {
                Some("created") => {
                    created.extend(e["ticket"]["id"].as_str().map(|id| (id, at)));
                }
                Some("moved") => {
                    let Some(id) = e["id"].as_str() else { continue };
                    match e["moved"]["to"].as_str() {
                        Some("assigned") => {
                            // はじめて渡したときだけ数える
                            if let Some(c) = created.remove(id).filter(|_| within(at)) {
                                to_give.push(at.saturating_sub(c));
                            }
                            given.insert(id, at);
                        }
                        Some("done") => {
                            to_do.extend(given.remove(id).filter(|_| within(at)).map(|g| at.saturating_sub(g)));
                        }
                        _ => {
                            given.remove(id);
                        }
                    }
                }
                Some("woke") => n.woke += within(at) as usize,
                _ => {}
            }
        }
        (n.ticket_given, n.ticket_done) = (Span::of(to_give), Span::of(to_do));
    }

    fn questions(&self, within: &impl Fn(u64) -> bool, n: &mut Numbers) {
        let mut asked: BTreeMap<&str, u64> = BTreeMap::new();
        let mut took = Vec::new();
        let mut reviews = BTreeSet::new();
        n.reviews_refused = self.questions.iter().filter(|e| e["t"] == "refused" && within(at(e))).count();
        for e in &self.questions {
            let (at, Some(id)) = (at(e), e["id"].as_str()) else { continue };
            match e["t"].as_str() {
                Some("asked" | "asked_permit") => {
                    n.asked += within(at) as usize;
                    let why = e["permit"]["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str);
                    let why: BTreeSet<&str> = why.filter(|_| within(at)).collect();
                    why.into_iter().for_each(|k| *n.permits.entry(k.into()).or_default() += 1);
                    asked.insert(id, at);
                    if e["review"].is_object() {
                        n.reviews += within(at) as usize;
                        reviews.insert(id);
                    }
                }
                Some("answered") => {
                    let review = reviews.contains(id) && within(at);
                    n.reviews_answered += review as usize;
                    n.reviews_fix += (review && e["answer"]["choice"] == crate::request::FIX) as usize;
                    took.extend(asked.remove(id).filter(|_| within(at)).map(|a| at.saturating_sub(a)));
                }
                _ => {}
            }
        }
        n.answered = Span::of(took);
    }

    fn subagents(&self, within: &impl Fn(u64) -> bool, n: &mut Numbers) {
        let mut started: BTreeMap<(&str, &str), u64> = BTreeMap::new();
        let mut took = Vec::new();
        for e in &self.subagents {
            let Some(session) = e["session"].as_str() else { continue };
            if let Some(id) = e["agent"]["id"].as_str() {
                started.insert((session, id), at(e));
            } else if let Some(from) = e["id"].as_str().and_then(|id| started.remove(&(session, id)))
                && within(at(e))
                && e["outcome"] != "unknown"
            {
                took.push(at(e).saturating_sub(from));
                n.subagents_cut += (e["outcome"] != "done") as usize;
            }
        }
        n.subagents = Span::of(took);
    }

    fn prs(&self, within: &impl Fn(u64) -> bool) -> Span {
        let mut took = Vec::new();
        for (_, task) in &self.tasks {
            let mut linked: BTreeMap<u64, u64> = BTreeMap::new();
            for e in task {
                let (at, Some(pr)) = (at(e), e["n"].as_u64()) else { continue };
                if e["t"] == "pr_linked" && e["state"] == "open" {
                    linked.entry(pr).or_insert(at);
                } else if e["t"] == "pr_seen" && e["state"] == "merged" {
                    took.extend(linked.remove(&pr).filter(|_| within(at)).map(|l| at.saturating_sub(l)));
                }
            }
        }
        Span::of(took)
    }

    /// 待ちは、期間にかかった分だけを数える
    fn waits(&self, from_ms: u64, to_ms: u64) -> Waits {
        use crate::waits::{Event, LONGEST_MS, Next, On};
        type Set = std::collections::BTreeSet<On>;
        let within = |at: u64| (from_ms..to_ms).contains(&at);
        let mut n = Waits { lines: self.waits.iter().filter(|l| within(l.at_ms)).count(), ..Default::default() };
        // タスクごとの、続いている待ちの始まりと、待っているもの
        let mut open: BTreeMap<&str, (u64, &Set, Option<Next>)> = BTreeMap::new();
        let mut add = |(start, on, next): (u64, &Set, Option<Next>), end: u64| {
            let ms = end.min(start + LONGEST_MS).min(to_ms).saturating_sub(start.max(from_ms));
            if !on.is_empty() && ms > 0 {
                n.total_ms += ms;
                on.iter().for_each(|o| *n.on.entry(*o).or_default() += ms);
                next.into_iter().for_each(|x| *n.next.entry(x).or_default() += ms);
            }
        };
        let mut ready: BTreeMap<(&str, u32), (&str, u64)> = BTreeMap::new();
        let mut merged = Vec::new();
        for l in &self.waits {
            match &l.ev {
                Event::Waiting { task, on, next } => {
                    if let Some(was) = open.insert(task, (l.at_ms, on, *next)) {
                        add(was, l.at_ms);
                    }
                }
                // 同じ commit なら、はじめに見たときから
                Event::Ready { task, n, head } => {
                    let e = ready.entry((task, *n)).or_insert((head, l.at_ms));
                    if e.0 != head {
                        *e = (head, l.at_ms);
                    }
                }
                // 人が読む出来事のためのもの
                Event::CiEnded { .. } => {}
            }
        }
        open.into_values().for_each(|was| add(was, u64::MAX));
        for (id, task) in &self.tasks {
            for e in task.iter().filter(|e| e["t"] == "pr_seen" && e["state"] == "merged") {
                let Some(pr) = e["n"].as_u64().and_then(|n| u32::try_from(n).ok()) else { continue };
                // マージした commit の CI が通ったのを見ていなければ、数えない
                let from = ready.remove(&(id.as_str(), pr)).filter(|(head, _)| e["head"] == *head).map(|(_, r)| r);
                merged.extend(from.filter(|_| within(at(e))).map(|r| at(e).saturating_sub(r)));
            }
        }
        n.merge = Span::of(merged);
        n
    }

    fn starts(&self, within: &impl Fn(u64) -> bool) -> Starts {
        use crate::room::Event;
        let mut n = Starts::default();
        let mut seen: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
        let second = self.starts.iter().filter_map(|l| match &l.ev {
            Event::Started { task, taken: true, .. } => Some(task.as_str()),
            _ => None,
        });
        let second: std::collections::BTreeSet<_> = second.collect();
        let heavy = self.queue.iter().filter(|e| {
            within(at(e))
                && (e["t"] == "ended" || e["t"] == "left")
                && e["weight"] == "heavy"
                && e["task"].as_str().is_some_and(|t| second.contains(t))
        });
        n.taken_heavy = Span::of(heavy.filter_map(|e| e["waited_ms"].as_u64()).collect());
        for l in self.starts.iter().filter(|l| within(l.at_ms)) {
            match &l.ev {
                Event::Started { human, taken, .. } => {
                    n.started += 1;
                    n.taken += *taken as usize;
                    n.by_human += *human as usize;
                }
                Event::Passed { taken, .. } => {
                    n.passed += 1;
                    n.taken_passed += *taken as usize;
                    for k in l.look.kinds() {
                        *n.passed_for.entry(k).or_default() += 1;
                    }
                }
                Event::Looked { .. } => {
                    n.looked += 1;
                    n.open += l.look.open() as usize;
                    for k in l.look.kinds() {
                        *n.lacks.entry(k).or_default() += 1;
                    }
                    let mut add = |name, v: f64| seen.entry(name).or_default().push(v);
                    let s = &l.look.numbers;
                    if let Some(m) = &s.mac {
                        add(LOAD, m.load);
                        add(FREE, m.free.into());
                        add(SWAP, m.swap_mb as f64 / 1024.0);
                    }
                    add(LEADS, s.busy.into());
                    add(WAITING, s.heavy_waiting as f64);
                }
            }
        }
        for (name, mut all) in seen {
            all.sort_by(f64::total_cmp);
            let (mid, end) = (all[all.len() / 2], if name == FREE { all[0] } else { all[all.len() - 1] });
            n.seen.insert(name.into(), (mid, end));
        }
        n
    }

    fn spare(&self, within: &impl Fn(u64) -> bool) -> SpareRuns {
        let mut n = SpareRuns::default();
        for e in &self.routines {
            if e["t"] == "skipped" && e["looks"].as_array().is_some_and(|l| !l.is_empty()) {
                n.passed += within(at(e)) as usize;
            }
            let (Some(id), Some(agent)) = (e["ticket"].as_str(), e["spare"].as_str()) else { continue };
            let from = at(e);
            n.started += within(from) as usize;
            let moves: Vec<_> = self.tickets.iter().filter(|m| m["t"] == "moved" && m["id"] == id).collect();
            let (mut merged, mut closed) = (None, None);
            for (i, m) in moves.iter().enumerate() {
                let to = m["moved"]["to"].as_str();
                closed = matches!(to, Some("done" | "cancelled")).then(|| at(m)).or(closed);
                let Some(task) = m["moved"]["assignee"]["task"].as_str() else { continue };
                let events = self.tasks.iter().filter(|(t, _)| t == task).flat_map(|(_, e)| e);
                // 渡しているあいだに結び付けた PR だけを、この仕事のものと見る(マージは、済ませたあとでもよい)
                let held = at(m)..moves.get(i + 1).map_or(u64::MAX, |m| at(m));
                merged = [merged, first_merge(events, held)].into_iter().flatten().min();
            }
            n.merged += merged.is_some_and(within) as usize;
            let Some(to) = closed.filter(|c| within(*c)) else { continue };
            n.closed += 1;
            // 使用量は間を空けて聞くので、終わったあとの最初の数字までを見る
            let seen = self.usage.iter().find(|l| l.agent.name() == agent && l.at_ms >= to).map_or(to, |l| l.at_ms);
            let spent = crate::usage::spent(&self.usage, |at| (from..=seen).contains(&at));
            let week = spent.iter().find(|s| s.agent == agent && s.name == crate::spare::WEEKLY);
            *n.used.entry(agent.into()).or_default() += week.map_or(0, |s| s.spent);
        }
        n
    }
}

/// `held` のあいだに結び付けた PR が、はじめにマージされた時刻
fn first_merge<'a>(events: impl Iterator<Item = &'a Value>, held: std::ops::Range<u64>) -> Option<u64> {
    let mut linked = BTreeSet::new();
    for e in events {
        let Some(pr) = e["n"].as_u64() else { continue };
        if e["t"] == "pr_linked" && held.contains(&at(e)) {
            linked.insert(pr);
        }
        if e["state"] == "merged" && linked.contains(&pr) {
            return Some(at(e));
        }
    }
    None
}

fn at(e: &Value) -> u64 {
    e["at_ms"].as_u64().unwrap_or(0)
}

/// タスクの記録の中の、ワークフローの出来事(答えと一緒に書いたものも)
fn flow_events(task: &[Value]) -> Vec<(u64, FlowEvent)> {
    let mut out = Vec::new();
    for e in task {
        let then = e["then"].as_array().filter(|_| e["t"] == "answered");
        for e2 in std::iter::once(e).chain(then.into_iter().flatten()).filter(|e| e["t"] == "flow") {
            out.extend(FlowEvent::deserialize(&e2["flow"]).ok().map(|ev| (at(e), ev)));
        }
    }
    out
}

/// 週の数字をまだ残していなければ、`stats.jsonl` に足す(月曜の 0:00 で区切る。本体が止まっていた週の分も足す)。次に足す
/// 時刻を返す
pub fn keep_weekly(data: &Path, now: u64) -> Result<Option<u64>> {
    let week = crate::routine::When::try_from("FREQ=WEEKLY;BYDAY=MO;BYHOUR=0".to_string())?;
    let path = data.join("stats.jsonl");
    let kept = read_repaired(&path)?.unwrap_or_default();
    let last =
        kept.split(|&c| c == b'\n').rev().find_map(|l| serde_json::from_slice::<Value>(l).ok()?["to_ms"].as_u64());
    // はじめては、終わったばかりの1週間から
    let mut from = match last {
        Some(at) => at,
        None => {
            let Some(end) = week.next_after(now.saturating_sub(7 * DAY)) else { return Ok(None) };
            let Some(start) = week.next_after(end.saturating_sub(8 * DAY)).filter(|s| *s < end) else {
                return Ok(None);
            };
            start
        }
    };
    let mut records = None;
    while let Some(to) = week.next_after(from) {
        if to > now {
            return Ok(Some(to));
        }
        if records.is_none() {
            records = Some(Records::load(data)?);
        }
        if let Some(r) = &records {
            append_json(&path, &r.period(from, to))?;
        }
        from = to;
    }
    Ok(None)
}

/// `garenne stats` の答え
#[derive(Serialize, Debug)]
pub struct Report {
    pub now: Period,
    /// 前の、同じ長さの期間
    pub before: Period,
    /// 新しいリードを始めた・見送った、最近のもの(時刻・わけ・そのときの数字)
    pub starts: Vec<String>,
    pub notes: Vec<&'static str>,
}

/// 数字に入っていないもの
const NOTES: [&str; 9] = [
    "列を使えずに並ばずに流したものは、記録が無いので入っていない",
    "本体がいないあいだに終わったものは、待った長さだけ入り、流した長さと終わり方は入っていない",
    "終わり方が残るのは macOS だけで、本体が流した段のものは、段の数字に入る",
    "枠を使った割合は、本体が動いて聞けたあいだの分。聞けないうちに 0% に戻ったなら、戻る前の分は入っていない",
    "余った枠で始めたものの使った分は、開いていたあいだに枠が増えた割合。同じときに動いたほかの仕事の分も混ざる",
    "動かして確かめる段の内訳は、Claude が動かしたものだけ。コマンドは頭のプログラムの名前で分け、中で何を流したかは見ない(cd app && swift build は cd)",
    "モデルごとの数字には、だれが進めたかの記録が無い段は入っていない",
    "タスクリードの待ちは、1分ごとに見たもの。CI の様子は3分ごと、マージされたかは5分ごとに GitHub に聞くので、その分ずれる。作業中のまま(表で流した検査の終わりを待つなど)の分と、CI が通ってすぐに本体がマージしたものの、マージまでの長さは入っていない。人が許したコマンドが動いているあいだは、人を待っている分にも入る",
    "空き具合は10分ごとと、余裕の無いものが変わったときに見たもの。変わり目が多いほど、その前後が多めに入る",
];

pub fn report(data: &Path, days: u32, now: u64) -> Result<Report> {
    let (r, len) = (Records::load(data)?, u64::from(days) * DAY);
    let mid = now.saturating_sub(len);
    Ok(Report {
        now: r.period(mid, now),
        before: r.period(mid.saturating_sub(len), mid),
        starts: crate::room::recent(data, 10)?,
        notes: NOTES.to_vec(),
    })
}

/// 人向けの出力。括弧の中は、前の期間の数字
pub fn print(r: &Report) {
    use crate::routine::time_label;
    let (n, b) = (&r.now.numbers, &r.before.numbers);
    println!("{} から {} まで(括弧の中は、その前の同じ長さの期間)", time_label(r.now.from_ms), time_label(r.now.to_ms));
    let len = |s: &Span| if s.count == 0 { "-".into() } else { length(s.median_ms) };
    let sum = |s: &Span| if s.count == 0 { "-".into() } else { length(s.total_ms) };
    println!("\n列で流したもの(種類\t回数\t真ん中\t合計\t待ちの合計\t落ちた・やめた)");
    let gone = b.commands.iter().filter(|o| !n.commands.iter().any(|c| (&c.name, c.light) == (&o.name, o.light)));
    let gone = gone.map(|o| Command { name: o.name.clone(), light: o.light, ..Default::default() });
    for c in n.commands.iter().cloned().chain(gone) {
        let old = b.commands.iter().find(|o| (&o.name, o.light) == (&c.name, c.light)).cloned().unwrap_or_default();
        println!(
            "  {}{}\t{}({})\t{}({})\t{}({})\t{}({})\t{}/{}({}/{})・{}({})",
            crate::visible_line(&c.name),
            if c.light { "(軽い)" } else { "" },
            c.ran.count,
            old.ran.count,
            len(&c.ran),
            len(&old.ran),
            sum(&c.ran),
            sum(&old.ran),
            sum(&c.waited),
            sum(&old.waited),
            c.failed,
            c.known,
            old.failed,
            old.known,
            c.left,
            old.left
        );
    }
    println!("\n重いものとして頼まれたものの待ち(かかった長さ\t回数\t待ちの真ん中\t待ちの合計)");
    for (what, s, old) in [
        ("1分以内に終わったもの", &n.short_waited, &b.short_waited),
        ("それより長かったもの", &n.long_waited, &b.long_waited),
    ] {
        println!("  {what}\t{}({})\t{}({})\t{}({})", s.count, old.count, len(s), len(old), sum(s), sum(old));
    }
    let aside = |n: &Numbers| n.commands.iter().fold((0, 0), |(a, l), c| (a + c.aside, l + c.aside_long));
    let ((all, long), (old_all, old_long)) = (aside(n), aside(b));
    println!("  重いものと並べて流した短いもの\t{all}({old_all})\tそのうち1分を超えた {long}({old_long})");
    println!(
        "  流す長さの見込みと実際の差\t{}({})\t真ん中 {}({})\t2倍より大きく外れた {}({})",
        n.guess_off.count,
        b.guess_off.count,
        len(&n.guess_off),
        len(&b.guess_off),
        n.guess_missed,
        b.guess_missed
    );
    println!("\nワークフローの段(段\t回数\t真ん中\t合計\t落ちた\t戻った\tこのまま進めた\tトークン)");
    let gone = b.steps.iter().filter(|o| !n.steps.iter().any(|s| s.name == o.name));
    let gone = gone.map(|o| Step { name: o.name.clone(), ..Default::default() });
    for s in n.steps.iter().cloned().chain(gone) {
        let old = b.steps.iter().find(|o| o.name == s.name).cloned().unwrap_or_default();
        println!(
            "  {}\t{}({})\t{}({})\t{}({})\t{}({})\t{}({})\t{}({})\t{}({})",
            crate::visible_line(&s.name),
            s.ran.count,
            old.ran.count,
            len(&s.ran),
            len(&old.ran),
            sum(&s.ran),
            sum(&old.ran),
            s.failed,
            old.failed,
            s.returned,
            old.returned,
            s.waived,
            old.waived,
            s.tokens,
            old.tokens
        );
    }
    println!("\nモデルごと(だれ\t回数\t真ん中\t直しに戻った・使えなかった\t採用した重い指摘\tトークン)");
    let same =
        |a: &Model, b: &Model| (&a.agent, &a.model, a.unknown, a.checks) == (&b.agent, &b.model, b.unknown, b.checks);
    let gone = b.models.iter().filter(|o| !n.models.iter().any(|m| same(m, o)));
    let gone = gone.map(|o| Model {
        agent: o.agent.clone(),
        model: o.model.clone(),
        unknown: o.unknown,
        checks: o.checks,
        ..Default::default()
    });
    for m in n.models.iter().cloned().chain(gone) {
        let old = b.models.iter().find(|o| same(o, &m)).cloned().unwrap_or_default();
        println!(
            "  {} {}({})\t{}({})\t{}({})\t{}({})\t{}({})\t{}({})",
            m.agent,
            crate::visible_line(m.model.as_deref().unwrap_or(if m.unknown {
                "モデルは分からない"
            } else {
                "既定のモデル"
            })),
            if m.checks { "見る" } else { "作る" },
            m.ran.count,
            old.ran.count,
            len(&m.ran),
            len(&old.ran),
            m.redone,
            old.redone,
            m.findings,
            old.findings,
            m.tokens,
            old.tokens
        );
    }
    let (v, old) = (&n.verify, &b.verify);
    println!("\n動かして確かめる段の内訳(回数\t合計)");
    for (what, s, was) in [
        ("通った", &v.passed, &old.passed),
        ("落ちた", &v.failed, &old.failed),
        ("通ったとも落ちたとも言えない", &v.void, &old.void),
    ] {
        println!("  {what}\t{}({})\t{}({})", s.count, was.count, sum(s), sum(was));
    }
    println!(
        "  何に使ったかが分かるもの\t{}({})\t{}({})",
        v.runs,
        old.runs,
        length(v.spent.total_ms),
        length(old.spent.total_ms)
    );
    println!("    モデルが考える・書く\t{}({})", length(v.spent.thinking_ms), length(old.spent.thinking_ms));
    let of = |v: &Verify, k: &str| v.spent.tools.get(k).copied().unwrap_or(0);
    let names: std::collections::BTreeSet<_> = v.spent.tools.keys().chain(old.spent.tools.keys()).collect();
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_by_key(|k| std::cmp::Reverse((of(v, k), of(old, k))));
    // 長いものから並べ、残りはまとめる
    const SHOWN: usize = 8;
    for k in names.iter().take(SHOWN) {
        println!("    {}\t{}({})", crate::visible_line(k), length(of(v, k)), length(of(old, k)));
    }
    if names.len() > SHOWN {
        let rest = |v: &Verify| length(names[SHOWN..].iter().map(|k| of(v, k)).sum());
        println!("    残りの {} 種類\t{}({})", names.len() - SHOWN, rest(v), rest(old));
    }
    println!("    うち、同じコマンドの流し直し\t{}({})", length(v.spent.repeated_ms), length(old.spent.repeated_ms));
    println!("\n流れ(回数\t真ん中)");
    for (what, s, old) in [
        ("チケットを書いてから渡すまで", &n.ticket_given, &b.ticket_given),
        ("渡してから済むまで", &n.ticket_done, &b.ticket_done),
        ("PR を結び付けてからマージまで", &n.pr_merged, &b.pr_merged),
        ("人に聞いてから答えまで", &n.answered, &b.answered),
        ("副エージェントが立ってから終わるまで", &n.subagents, &b.subagents),
    ] {
        println!("  {what}\t{}({})\t{}({})", s.count, old.count, len(s), len(old));
    }
    println!("  止められた・失敗した副エージェントの数\t{}({})", n.subagents_cut, b.subagents_cut);
    println!("  人に聞いた数\t{}({})", n.asked, b.asked);
    let count = |m: &BTreeMap<String, usize>, k: &str| m.get(k).copied().unwrap_or(0);
    let mut why: Vec<&String> = n.permits.keys().chain(b.permits.keys()).collect::<BTreeSet<_>>().into_iter().collect();
    why.sort_by_key(|k| std::cmp::Reverse(count(&n.permits, k)));
    for k in why {
        let rule = crate::scope::RULES.iter().find(|r| r.kind.name() == *k).map_or(k.as_str(), |r| r.name);
        println!("    うち、許し「{}」\t{}({})", crate::visible_line(rule), count(&n.permits, k), count(&b.permits, k));
    }
    println!(
        "  レビューを頼んだ数\t{}({})\t答え {}({})\t直してほしい {}({})\t欠けがあって断った {}({})",
        n.reviews,
        b.reviews,
        n.reviews_answered,
        b.reviews_answered,
        n.reviews_fix,
        b.reviews_fix,
        n.reviews_refused,
        b.reviews_refused
    );
    println!("  メインエージェントを起こした数\t{}({})", n.woke, b.woke);
    let did = |n: &Numbers, k: &[&str]| k.iter().filter_map(|k| n.ask_stops.get(*k)).sum::<usize>();
    let both = |k: &[&str]| format!("{}({})", did(n, k), did(b, k));
    println!(
        "  メインエージェントの返事を見た数\t{}\t決まった形で許しを聞いた {}\t形を通さずに聞いて\t止めた {}\t直って通った {}\t直らずに通した {}\t読めずに通した {}\t本体に聞けずに通した(メインエージェントでないものも入る) {}",
        both(&["plain", "fine", "stopped", "fixed", "let_go"]),
        both(&["fine"]),
        both(&["stopped"]),
        both(&["fixed"]),
        both(&["let_go"]),
        both(&["unseen"]),
        both(&["no_core"])
    );
    let (w, old) = (&n.waits, &b.waits);
    // 測っていない期間を、待ちが無かったように見せない
    let time = |w: &Waits, ms: u64| if w.lines == 0 { "-".into() } else { length(ms) };
    println!("\nタスクリードの待ち(タスクごとの合計。重なった待ちは、どれにも入る)");
    println!("  手を止めていた\t{}({})", time(w, w.total_ms), time(old, old.total_ms));
    let on: std::collections::BTreeSet<_> = w.on.keys().chain(old.on.keys()).collect();
    for o in on {
        let of = |w: &Waits| time(w, w.on.get(o).copied().unwrap_or(0));
        println!("  待っていたもの:{}\t{}({})", o.label(), of(w), of(old));
    }
    for (what, x) in [
        ("同じリポジトリにあった", crate::waits::Next::Here),
        ("ほかのリポジトリにだけあった", crate::waits::Next::Elsewhere),
    ] {
        let of = |w: &Waits| time(w, w.next.get(&x).copied().unwrap_or(0));
        println!("  そのうち、渡せるチケットが{what}\t{}({})", of(w), of(old));
    }
    println!(
        "  CI が通ってからマージまで\t{}({})\t真ん中 {}({})\t合計 {}({})",
        w.merge.count,
        old.merge.count,
        len(&w.merge),
        len(&old.merge),
        sum(&w.merge),
        sum(&old.merge)
    );
    println!("\nClaude と Codex の枠(使った割合の合計\tいちばん高かった割合)");
    let gone = b.usage.iter().filter(|o| !n.usage.iter().any(|u| (&u.agent, &u.name) == (&o.agent, &o.name)));
    let gone = gone.map(|o| crate::usage::Spent { agent: o.agent.clone(), name: o.name.clone(), ..Default::default() });
    for u in n.usage.iter().cloned().chain(gone) {
        let old = b.usage.iter().find(|o| (&o.agent, &o.name) == (&u.agent, &u.name)).cloned().unwrap_or_default();
        let name = crate::visible_line(&u.name);
        println!("  {} {name}\t{}%({}%)\t{}%({}%)", u.agent, u.spent, old.spent, u.peak, old.peak);
    }
    let (s, old) = (&n.spare, &b.spare);
    println!(
        "\n余った枠で始めた routine\t始めた {}({})\t見送った {}({})\t終わった {}({})\tマージまで行った {}({})",
        s.started, old.started, s.passed, old.passed, s.closed, old.closed, s.merged, old.merged
    );
    let agents: std::collections::BTreeSet<_> = s.used.keys().chain(old.used.keys()).collect();
    for a in agents {
        let of = |m: &BTreeMap<String, u32>| m.get(a).copied().unwrap_or(0);
        println!("  {} の週の枠\t{}%({}%)", crate::visible_line(a), of(&s.used), of(&old.used));
    }
    let (s, old) = (&n.starts, &b.starts);
    println!(
        "\n新しいタスクリード\t始めた {}({})\t(人が始めた {}({}))\t見送った {}({})\t余裕のあった回数 {}/{}({}/{})",
        s.started, old.started, s.by_human, old.by_human, s.passed, old.passed, s.open, s.looked, old.open, old.looked
    );
    println!(
        "  待つあいだに始めた2つ目\t始めた {}({})\t見送った {}({})\tその仕事の重い処理 {} 件({})\t待ちの合計 {}({})",
        s.taken,
        old.taken,
        s.taken_passed,
        old.taken_passed,
        s.taken_heavy.count,
        old.taken_heavy.count,
        sum(&s.taken_heavy),
        sum(&old.taken_heavy)
    );
    let kinds: std::collections::BTreeSet<_> = s.lacks.keys().chain(old.lacks.keys()).collect();
    for k in kinds {
        let of = |m: &BTreeMap<_, usize>| m.get(k).copied().unwrap_or(0);
        println!("  余裕が無かったわけ:{}\t{}({})", k.label(), of(&s.lacks), of(&old.lacks));
    }
    let kinds: std::collections::BTreeSet<_> = s.passed_for.keys().chain(old.passed_for.keys()).collect();
    for k in kinds {
        let of = |m: &BTreeMap<_, usize>| m.get(k).copied().unwrap_or(0);
        println!("  見送ったわけ:{}\t{}({})", k.label(), of(&s.passed_for), of(&old.passed_for));
    }
    for (name, (mid, end)) in &s.seen {
        let was = old.seen.get(name).map_or("-".into(), |(m, e)| format!("{m:.1}・{e:.1}"));
        println!("  {}\t真ん中 {mid:.1}・端 {end:.1}({was})", crate::visible_line(name));
    }
    r.starts.iter().for_each(|l| println!("  {}", crate::visible_line(l)));
    println!();
    r.notes.iter().for_each(|w| println!("注意:{w}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T: u64 = 1_798_000_000_000;

    #[test]
    fn a_command_is_named_without_its_arguments() {
        for (cmd, want) in [
            ("nix flake check --max-jobs 1", "nix flake check"),
            ("nix build .#app", "nix build"),
            ("nix develop -c cargo test one_test", "cargo test"),
            ("nix develop", "nix develop"),
            ("TOKEN=abc ./scripts/check.sh hunter2", "check.sh"),
            ("sh -c 'curl -H secret'", "sh"),
            ("curl hunter2", "curl"),
            ("npm run test -- x", "npm run test"),
            ("cargo --version", "cargo"),
            ("'a b' c", "(ほか)"),
            ("(実機チェック)", "(ほか)"),
            ("", "-"),
        ] {
            assert_eq!(kind(cmd), want, "{cmd}");
        }
    }

    fn records() -> Records {
        let ended = |at: u64, cmd: &str, ran: u64, exit: Option<i32>| json!({ "t": "ended", "at_ms": at, "cmd": cmd, "weight": "heavy", "waited_ms": 10, "ran_ms": ran, "exit": exit });
        let flow = |at: u64, ev: Value| json!({ "t": "flow", "at_ms": at, "flow": ev });
        let run = |at: u64, n: u32| flow(at, json!({ "k": "run", "n": n, "head": "h" }));
        let review = json!({ "agent": "claude", "tier": "light", "usage": { "total": 50 } });
        Records {
            queue: vec![
                ended(T, "nix flake check -L", 100, Some(0)),
                ended(T + 1, "nix flake check", 300, Some(1)),
                ended(T + 2, "nix flake check", 200, None),
                json!({ "t": "left", "at_ms": T, "cmd": "nix flake check", "weight": "heavy", "waited_ms": 5 }),
                json!({ "t": "started", "at_ms": T, "cmd": "nix flake check", "weight": "heavy" }),
                ended(T - 1, "cargo test a", 7, Some(0)),
            ],
            tickets: vec![
                json!({ "t": "created", "at_ms": T - 50, "ticket": { "id": "tk-a" } }),
                json!({ "t": "moved", "at_ms": T, "id": "tk-a", "moved": { "to": "assigned" } }),
                json!({ "t": "moved", "at_ms": T + 1, "id": "tk-a", "moved": { "to": "assigned" } }),
                json!({ "t": "moved", "at_ms": T + 31, "id": "tk-a", "moved": { "to": "done" } }),
                json!({ "t": "woke", "at_ms": T }),
            ],
            ask_stops: vec![json!({ "did": "stopped", "at_ms": T }), json!({ "did": "stopped", "at_ms": 1 })],
            subagents: vec![
                json!({ "t": "started", "at_ms": T - 1, "session": "s", "agent": { "id": "a" } }),
                json!({ "t": "started", "at_ms": T, "session": "s", "agent": { "id": "b" } }),
                json!({ "t": "started", "at_ms": T, "session": "s", "agent": { "id": "c" } }),
                json!({ "t": "ended", "at_ms": T + 3, "session": "s", "id": "a", "outcome": "done" }),
                json!({ "t": "ended", "at_ms": T + 6, "session": "s", "id": "b", "outcome": "stopped" }),
                json!({ "t": "ended", "at_ms": T + 9, "session": "s", "id": "c", "outcome": "unknown" }),
            ],
            usage: Vec::new(),
            routines: Vec::new(),
            starts: Vec::new(),
            waits: Vec::new(),
            questions: vec![
                json!({ "t": "asked_permit", "at_ms": T, "id": "q-a", "permit": { "reasons": ["swap", "merge"] } }),
                json!({ "t": "answered", "at_ms": T + 9, "id": "q-a" }),
                json!({ "t": "asked", "at_ms": T + 1, "id": "q-b", "review": { "head": "h" } }),
                json!({ "t": "answered", "at_ms": T + 100, "id": "q-b", "answer": { "choice": "fix" } }),
                json!({ "t": "refused", "at_ms": T + 2, "by": "a", "why": ["x"] }),
            ],
            models: Default::default(),
            tasks: vec![(
                "t-a".into(),
                vec![
                    json!({ "t": "pr_linked", "at_ms": T - 5, "n": 1, "state": "open" }),
                    json!({ "t": "pr_seen", "at_ms": T + 5, "n": 1, "state": "merged" }),
                    json!({ "t": "pr_seen", "at_ms": T + 6, "n": 1, "state": "merged" }),
                    flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
                    run(T, 1),
                    flow(
                        T + 4,
                        json!({ "k": "ended", "n": 1, "result": "passed", "next": { "to": "step", "step": "check" } }),
                    ),
                    run(T + 5, 2),
                    flow(
                        T + 8,
                        json!({ "k": "ended", "n": 2, "result": "failed", "next": { "to": "step", "step": "impl" } }),
                    ),
                    run(T + 9, 3),
                    flow(
                        T + 10,
                        json!({ "k": "ended", "n": 3, "result": "passed", "next": { "to": "step", "step": "check" } }),
                    ),
                    run(T + 11, 4),
                    flow(
                        T + 12,
                        json!({ "k": "ended", "n": 4, "result": "failed", "next": { "to": "ask", "reason": "x", "limit": true } }),
                    ),
                    json!({ "t": "answered", "at_ms": T + 13, "then": [
                    { "t": "flow", "flow": { "k": "passed", "n": 5, "result": "waived", "head": "h", "next": { "to": "step", "step": "eye" } } },
                ] }),
                    run(T + 14, 6),
                    flow(T + 20, json!({ "k": "reviewed", "n": 6, "review": review, "next": { "to": "finish" } })),
                    // 始め直しても、前の回を数える
                    flow(T + 21, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
                ],
            )],
        }
    }

    #[test]
    fn numbers_are_counted_in_the_period_they_ended() {
        let r = records();
        let n = r.period(T, T + 100).numbers;
        let c = &n.commands[0];
        assert_eq!((n.commands.len(), c.name.as_str(), c.light), (1, "nix flake check", false));
        assert_eq!(c.ran, Span { count: 3, median_ms: 200, total_ms: 600 });
        assert_eq!((c.waited.total_ms, c.known, c.failed, c.left), (35, 2, 1, 1));
        assert_eq!((c.aside, c.aside_long), (0, 0));
        assert_eq!((n.short_waited.total_ms, n.long_waited.count), (30, 0));
        let step = |name: &str| n.steps.iter().find(|s| s.name == name).unwrap();
        assert_eq!(step("impl").ran, Span { count: 2, median_ms: 2, total_ms: 5 });
        let check = step("check");
        assert_eq!((check.ran.count, check.failed, check.returned, check.waived), (2, 2, 1, 1));
        assert_eq!((step("eye").tokens, step("eye").ran.total_ms), (50, 6));
        let one = |ms| Span { count: 1, median_ms: ms, total_ms: ms };
        assert_eq!((&n.ticket_given, &n.ticket_done, &n.pr_merged), (&one(50), &one(30), &one(10)));
        assert_eq!((n.asked, &n.answered, n.woke), (2, &one(9), 1));
        assert_eq!(n.permits, [("merge".to_string(), 1), ("swap".to_string(), 1)].into());
        assert_eq!(n.ask_stops, BTreeMap::from([("stopped".into(), 1)]));
        assert_eq!((n.reviews, n.reviews_fix, n.reviews_refused), (1, 0, 1));
        let next = r.period(T + 100, T + 200).numbers;
        assert_eq!((next.reviews_answered, next.reviews_fix), (1, 1));
        // 判定が次の週になったレビューは、判定した週に落ちたと数える。途中で止まったものの長さは数えない
        let flow = |at: u64, ev: Value| json!({ "t": "flow", "at_ms": at, "flow": ev });
        let finding = json!({ "severity": "important", "file": "a", "line": 1, "summary": "s", "scenario": "c" });
        let review = json!({ "agent": "codex", "tier": "light", "findings": [finding] });
        let late = Records {
            models: Default::default(),
            tasks: vec![(
                "t-b".into(),
                vec![
                    flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "eye" })),
                    flow(T, json!({ "k": "run", "n": 1, "head": "h" })),
                    flow(T + 20, json!({ "k": "run", "n": 2, "head": "h" })),
                    flow(T + 30, json!({ "k": "reviewed", "n": 2, "review": review })),
                    flow(
                        T + 60,
                        json!({ "k": "judged", "n": 2, "judgements": [{ "finding": 1, "accept": true }], "next": { "to": "step", "step": "impl" } }),
                    ),
                ],
            )],
            routines: Vec::new(),
            starts: Vec::new(),
            waits: Vec::new(),
            queue: Vec::new(),
            tickets: Vec::new(),
            questions: Vec::new(),
            subagents: Vec::new(),
            ask_stops: Vec::new(),
            usage: Vec::new(),
        };
        let eye = |from, to| late.period(from, to).numbers.steps.remove(0);
        let (first, next) = (eye(T, T + 50), eye(T + 50, T + 100));
        assert_eq!((first.ran.total_ms, first.failed, next.failed, next.returned), (10, 0, 1, 1));
        // 前の期間
        let b = r.period(T - 100, T).numbers;
        assert_eq!((b.commands.len(), b.commands[0].name.as_str(), b.asked), (1, "cargo test", 0));
        assert_eq!(b.ticket_given, Span::default());
        // 副エージェント:終わり方の分からないものは、長さに入れない
        let n = r.period(T, T + 100).numbers;
        assert_eq!((n.subagents.count, n.subagents.total_ms, n.subagents_cut), (2, 10, 1));
    }

    #[test]
    fn verifying_is_split_even_when_it_gives_no_answer() {
        let flow = |at: u64, ev: Value| json!({ "t": "flow", "at_ms": at, "flow": ev });
        let def = "description = \"x\"\n[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
                   [[step]]\nid = \"verify\"\nkind = \"verify\"\ntier = \"standard\"\non_fail = \"impl\"\n";
        let spent = json!({ "total_ms": 30, "thinking_ms": 10, "repeated_ms": 5, "tools": { "swift build": 20 } });
        let events = vec![
            flow(T, json!({ "k": "started", "name": "w", "def": def, "first": "verify" })),
            flow(T, json!({ "k": "run", "n": 1, "head": "h" })),
            flow(T + 40, json!({ "k": "spent", "n": 1, "spent": spent })),
            flow(T + 40, json!({ "k": "ended", "n": 1, "result": "void", "next": { "to": "ask", "reason": "x" } })),
        ];
        let n = Records { tasks: vec![("t-a".into(), events)], ..records() }.period(T, T + 100).numbers.verify;
        assert_eq!((n.void.count, n.void.total_ms, n.passed.count, n.runs), (1, 40, 0, 1));
        assert_eq!((n.spent.thinking_ms, n.spent.tools["swift build"]), (10, 20));
    }

    #[test]
    fn models_are_compared_by_what_they_made_and_checked() {
        let flow = |at: u64, ev: Value| json!({ "t": "flow", "at_ms": at, "flow": ev });
        let run = |at: u64, n: u32| flow(at, json!({ "k": "run", "n": n, "head": "h" }));
        let made = |at: u64, n: u32, session: Option<&str>, agent: &str, model: &str| {
            let pick = json!({ "model": model, "why": { "by": "first", "profile": "p" } });
            flow(at, json!({ "k": "made", "n": n, "made": { "session": session, "agent": agent, "pick": pick } }))
        };
        let to = |at: u64, n: u32, step: &str| {
            flow(at, json!({ "k": "ended", "n": n, "result": "passed", "next": { "to": "step", "step": step } }))
        };
        let finding = |s: &str| json!({ "severity": s, "file": "a", "line": 1, "summary": "s", "scenario": "c" });
        let review = json!({ "agent": "codex", "tier": "heavy", "findings": [finding("important"), finding("important"), finding("nit")],
            "usage": { "total": 50 } });
        let judged = json!([{ "finding": 1, "accept": true }, { "finding": 2, "accept": false }]);
        let events = vec![
            flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
            run(T, 1),
            made(T + 9, 1, Some("claude-a"), "claude", "m"),
            to(T + 10, 1, "eye"),
            run(T + 10, 2),
            made(T + 10, 2, None, "codex", "x"),
            flow(T + 30, json!({ "k": "reviewed", "n": 2, "review": review })),
            flow(
                T + 31,
                json!({ "k": "judged", "n": 2, "judgements": judged, "next": { "to": "step", "step": "impl" } }),
            ),
            run(T + 31, 3),
            made(T + 40, 3, Some("codex-b"), "codex", "x"),
            to(T + 41, 3, "more"),
            // 落ちずに、次の作る段に進んだ
            run(T + 41, 4),
            made(T + 45, 4, Some("codex-b"), "codex", "x"),
            to(T + 46, 4, "eye"),
            run(T + 46, 5),
            made(T + 46, 5, None, "claude", "m"),
            flow(
                T + 50,
                json!({ "k": "reviewed", "n": 5, "review": { "agent": "claude", "tier": "heavy", "findings": [] }, "next": { "to": "finish" } }),
            ),
            // 直さずに、1つのモデルで通ったもの
            flow(T + 60, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
            run(T + 60, 1),
            made(T + 65, 1, Some("claude-a"), "claude", "m"),
            to(T + 65, 1, "eye"),
            run(T + 65, 2),
            made(T + 65, 2, None, "codex", "x"),
            flow(
                T + 72,
                json!({ "k": "reviewed", "n": 2, "review": { "agent": "codex", "tier": "heavy", "findings": [] }, "next": { "to": "finish" } }),
            ),
        ];
        let r = Records { tasks: vec![("t-a".into(), events)], ..records() };
        let got = |from, to, agent: &str, checks: bool| {
            let all = r.period(from, to).numbers.models;
            let m = all.into_iter().find(|m| m.agent == agent && m.checks == checks).unwrap_or_default();
            (m.ran.total_ms, m.redone, m.findings, m.tokens)
        };
        let all = |agent, checks| got(T, T + 100, agent, checks);
        // 指摘を受けて直しに戻ったのは、はじめに作ったほう
        assert_eq!(all("claude", false), (15, 1, 1, 0));
        assert_eq!(all("codex", true), (27, 0, 1, 50));
        assert_eq!(all("codex", false), (15, 0, 0, 0));
        assert_eq!(all("claude", true), (4, 0, 0, 0));
        // 直しに戻ったのと指摘は、判定したときに数える(直し終わる前でも)
        assert_eq!(got(T, T + 31, "claude", false), (10, 0, 0, 0));
        assert_eq!(got(T + 31, T + 32, "claude", false), (0, 1, 1, 0));
        assert_eq!(got(T + 31, T + 32, "codex", true), (0, 0, 1, 0));

        // モデルの記録が無いものは、既定のモデルと分ける
        let bare = |at: u64, n: u32| {
            flow(at, json!({ "k": "made", "n": n, "made": { "session": "claude-a", "agent": "claude" } }))
        };
        let events = vec![
            flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
            run(T, 1),
            bare(T + 5, 1),
            to(T + 5, 1, "eye"),
            run(T + 5, 2),
            made(T + 5, 2, None, "codex", "x"),
            flow(
                T + 9,
                json!({ "k": "reviewed", "n": 2, "review": { "agent": "codex", "tier": "heavy", "findings": [finding("important")] } }),
            ),
            flow(
                T + 10,
                json!({ "k": "judged", "n": 2, "judgements": [{ "finding": 1, "accept": true }], "next": { "to": "step", "step": "impl" } }),
            ),
            run(T + 10, 3),
            bare(T + 40, 3),
            flow(T + 40, json!({ "k": "ended", "n": 3, "result": "passed", "next": { "to": "finish" } })),
        ];
        let models = Records { tasks: vec![("t-a".into(), events)], ..records() }.period(T, T + 100).numbers.models;
        let m = models.iter().find(|m| !m.checks).unwrap();
        assert_eq!((m.unknown, m.model.as_deref(), m.ran.total_ms), (true, None, 35));

        // 担当の記録を書けなかった直しのあとの指摘は、前に作ったものに付けない。流さずに終えた実機チェックは数えない
        let on = |at: u64, n: u32| flow(at, json!({ "k": "run", "n": n, "head": "h2" }));
        let events = vec![
            flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
            run(T, 1),
            made(T + 5, 1, Some("claude-a"), "claude", "m"),
            to(T + 5, 1, "impl"),
            on(T + 5, 2),
            to(T + 9, 2, "eye"),
            on(T + 9, 3),
            made(T + 9, 3, None, "codex", "x"),
            flow(
                T + 12,
                json!({ "k": "reviewed", "n": 3, "review": { "agent": "codex", "tier": "heavy", "findings": [finding("important")] } }),
            ),
            flow(
                T + 13,
                json!({ "k": "judged", "n": 3, "judgements": [{ "finding": 1, "accept": true }], "next": { "to": "step", "step": "check" } }),
            ),
            on(T + 13, 4),
            made(T + 13, 4, None, "claude", "v"),
            flow(T + 20, json!({ "k": "ended", "n": 4, "result": "void", "next": { "to": "ask", "reason": "x" } })),
        ];
        let models = Records { tasks: vec![("t-a".into(), events)], ..records() }.period(T, T + 100).numbers.models;
        let by = |m: &str| models.iter().find(|x| x.model.as_deref() == Some(m));
        assert_eq!(by("m").map(|m| (m.ran.count, m.redone, m.findings)), Some((1, 0, 0)));
        assert_eq!(by("x").map(|m| m.findings), Some(1));
        assert!(by("v").is_none());

        // 段の外で直したものへの指摘も、前に作ったものに付けない。中身を変えずに終えた段は、作ったものに数えない
        let judged = |head: &str| {
            let events = vec![
                flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
                run(T, 1),
                made(T + 5, 1, Some("claude-a"), "claude", "m"),
                to(T + 5, 1, "impl"),
                run(T + 5, 2),
                made(T + 6, 2, Some("codex-b"), "codex", "n"),
                to(T + 6, 2, "eye"),
                flow(T + 9, json!({ "k": "run", "n": 3, "head": head })),
                made(T + 9, 3, None, "codex", "x"),
                flow(
                    T + 12,
                    json!({ "k": "reviewed", "n": 3, "review": { "agent": "codex", "tier": "heavy", "findings": [finding("important")] } }),
                ),
                flow(
                    T + 13,
                    json!({ "k": "judged", "n": 3, "judgements": [{ "finding": 1, "accept": true }], "next": { "to": "step", "step": "impl" } }),
                ),
            ];
            let models = Records { tasks: vec![("t-a".into(), events)], ..records() }.period(T, T + 100).numbers.models;
            let of = |m: &str| models.iter().find(|x| x.model.as_deref() == Some(m)).map(|m| m.findings);
            (of("m"), of("n"))
        };
        assert_eq!((judged("h"), judged("h2")), ((Some(1), Some(0)), (Some(0), Some(0))));

        // 前の版の、見る段の結果だけの記録も数える
        let old = json!({ "agent": "codex", "model": "o", "tier": "heavy", "findings": [], "usage": { "total": 7 } });
        let events = vec![
            flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" })),
            run(T, 1),
            bare(T + 5, 1),
            to(T + 5, 1, "eye"),
            run(T + 5, 2),
            flow(T + 9, json!({ "k": "reviewed", "n": 2, "review": old, "next": { "to": "step", "step": "verify" } })),
            flow(T + 10, json!({ "k": "passed", "n": 3, "result": "waived", "head": "h", "next": { "to": "finish" } })),
        ];
        let models = Records { tasks: vec![("t-a".into(), events)], ..records() }.period(T, T + 100).numbers.models;
        let m = models.iter().find(|m| m.checks).unwrap();
        assert_eq!((m.model.as_deref(), m.unknown, m.ran.total_ms, m.tokens), (Some("o"), false, 4, 7));
    }

    /// 段の記録は、最初のターンが終わる前に、系列の名前だけで書かれることがある。実際のモデルは、進めたセッションの記録から取る
    #[test]
    fn a_step_is_counted_under_the_model_its_session_used() {
        let flow = |at: u64, ev: Value| json!({ "t": "flow", "at_ms": at, "flow": ev });
        let step = |at: u64, n: u32, id: &str, asked: Option<&str>| {
            let pick = asked.map(|m| json!({ "model": m, "why": { "by": "named" } }));
            let made = json!({ "session": id, "agent": "claude", "pick": pick });
            [
                flow(at, json!({ "k": "run", "n": n, "head": "h" })),
                flow(at + 2, json!({ "k": "made", "n": n, "made": made })),
                flow(
                    at + 3,
                    json!({ "k": "ended", "n": n, "result": "passed", "next": { "to": "step", "step": "impl" } }),
                ),
            ]
        };
        let mut events = vec![flow(T, json!({ "k": "started", "name": "w", "def": "", "first": "impl" }))];
        // c は、バージョン付きの ID で始めた段が済んだあとに、別のモデルで始め直した。d は、シェルで立てたので、選んだ記録が無い
        let steps = [
            step(T, 1, "a", Some("opus")),
            step(T + 20, 2, "a", Some("opus")),
            step(T + 40, 3, "b", Some("opus")),
            step(T + 50, 4, "c", Some("claude-opus-5-5")),
            step(T + 60, 5, "d", None),
            step(T + 70, 6, "e", Some("sonnet")),
        ];
        events.extend(steps.into_iter().flatten());
        // a は、最初の段が済んだあとに届き、あとで替わった。b の記録は無い
        let used = vec![(T + 5, Some("claude-opus-5-6".to_string())), (T + 15, Some("claude-opus-5-7".to_string()))];
        let of = |id: &str, l| (id.to_string(), (crate::session::Agent::Claude, l));
        let sessions = crate::session::Models::from([
            of("a", used),
            of("c", vec![(T + 80, Some("claude-sonnet-5-6".into()))]),
            // 段のあとで、始め直してから届いた
            of("e", vec![(T + 65, None), (T + 75, None), (T + 85, Some("claude-fable-5-2".into()))]),
            of("d", vec![(T + 55, Some("claude-opus-5-7".into()))]),
        ]);
        let r = Records { tasks: vec![("t-a".into(), events)], models: sessions, ..records() };
        let mut got: Vec<_> = r.period(T, T + 100).numbers.models.into_iter().filter_map(|m| m.model).collect();
        got.sort();
        // 選んだ記録の無い d も、同じモデルの行にまとまる
        assert_eq!(got, ["claude-opus-5-5", "claude-opus-5-6", "claude-opus-5-7", "opus", "sonnet"]);
    }

    #[test]
    fn what_ran_beside_a_heavy_one_is_counted() {
        let long = crate::queue::SHORT_MS + 1;
        let ended = |ran: u64, waited: u64, aside: bool| json!({ "t": "ended", "at_ms": T, "cmd": "swift build", "weight": "heavy", "waited_ms": waited, "ran_ms": ran, "exit": 0, "aside": aside });
        let queue = vec![ended(5, 1, true), ended(5, 7, false), ended(long, 2, true), ended(long, 9, false)];
        let n = Records { queue, ..records() }.period(T, T + 1).numbers;
        let c = &n.commands[0];
        assert_eq!((c.ran.count, c.aside, c.aside_long), (4, 2, 1));
        assert_eq!((n.short_waited.total_ms, n.long_waited.total_ms), (8, 11));
        let guessed = |guess: Option<u64>, ran: u64| json!({ "t": "ended", "at_ms": T, "cmd": "x", "weight": "heavy", "guess_ms": guess, "ran_ms": ran });
        let queue = vec![
            guessed(None, 5),
            guessed(Some(9000), 1000),
            guessed(Some(9000), 90_000),
            guessed(Some(90_000), 60_000),
        ];
        let n = Records { queue, ..records() }.period(T, T + 1).numbers;
        assert_eq!((n.guess_off.count, n.guess_off.median_ms, n.guess_missed), (3, 30_000, 1));
    }

    #[test]
    fn work_started_on_spare_quota_is_followed_to_its_merge() {
        let week = |at_ms: u64, used: u32| {
            let windows = vec![crate::usage::UsageWindow { name: "週".into(), used, resets_ms: Some(T + 9 * DAY) }];
            crate::usage::Line { at_ms, agent: crate::session::Agent::Codex, windows, why: None }
        };
        let give = |at: u64, id: &str, task: &str| json!({ "t": "moved", "at_ms": at, "id": id, "moved": { "to": "assigned", "assignee": { "task": task } } });
        let r = Records {
            models: Default::default(),
            routines: vec![
                json!({ "t": "skipped", "at_ms": T, "why": "x", "looks": [{ "agent": "codex", "keep": 40 }] }),
                json!({ "t": "skipped", "at_ms": T, "why": "前の回" }),
                json!({ "t": "wrote", "at_ms": T + 10, "ticket": "tk-a", "spare": "codex" }),
                json!({ "t": "wrote", "at_ms": T + 11, "ticket": "tk-b" }),
            ],
            tickets: vec![
                give(T + 20, "tk-a", "t-a"),
                give(T + 20, "tk-b", "t-b"),
                json!({ "t": "moved", "at_ms": T + 60, "id": "tk-a", "moved": { "to": "done" } }),
            ],
            tasks: vec![(
                "t-a".into(),
                vec![
                    json!({ "t": "pr_linked", "at_ms": T + 5, "n": 1, "state": "open" }),
                    json!({ "t": "pr_seen", "at_ms": T + 25, "n": 1, "state": "merged" }),
                    json!({ "t": "pr_linked", "at_ms": T + 30, "n": 2, "state": "open" }),
                    json!({ "t": "pr_seen", "at_ms": T + 50, "n": 2, "state": "merged" }),
                    json!({ "t": "pr_linked", "at_ms": T + 65, "n": 3, "state": "open" }),
                    json!({ "t": "pr_seen", "at_ms": T + 90, "n": 3, "state": "merged" }),
                ],
            )],
            starts: Vec::new(),
            waits: Vec::new(),
            usage: vec![week(T, 10), week(T + 40, 13), week(T + 70, 14), week(T + 80, 20)],
            queue: Vec::new(),
            questions: Vec::new(),
            subagents: Vec::new(),
            ask_stops: Vec::new(),
        };
        let of = |from, to| r.period(from, to).numbers.spare;
        let used = BTreeMap::from([("codex".to_string(), 4)]);
        assert_eq!(of(T, T + 100), SpareRuns { started: 1, passed: 1, closed: 1, merged: 1, used });
        // 渡す前から結び付いていた PR と、担当を外れたあとの PR のマージは、数えない
        assert_eq!((of(T, T + 40).merged, of(T + 40, T + 55).merged), (0, 1));
    }

    #[test]
    fn waits_are_counted_for_the_part_in_the_period() {
        use crate::waits::{Event, LONGEST_MS, Next, On, record};
        let dir = std::env::temp_dir().join(format!("garenne-waits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tasks/t-aaaaaa")).unwrap();
        let wait = |on: &[On]| Event::Waiting {
            task: "t-aaaaaa".into(),
            on: on.iter().copied().collect(),
            next: on.first().map(|_| if on.contains(&On::Queue) { Next::Here } else { Next::Elsewhere }),
        };
        let ready = |head: &str| Event::Ready { task: "t-aaaaaa".into(), n: 1, head: head.into() };
        for (at, ev) in [
            (T - 100, wait(&[On::Queue])),
            (T + 50, wait(&[On::Ci, On::Human])),
            (T + 80, wait(&[])),
            (T + 90, ready("old")),
            (T + 100, ready("h")),
            (T + 120, ready("h")),
            (T + 200, wait(&[On::Merge])),
        ] {
            record(&dir, at, ev).unwrap();
        }
        let seen = json!({ "t": "pr_seen", "at_ms": T + 300, "n": 1, "state": "merged", "head": "h" });
        std::fs::write(dir.join("tasks/t-aaaaaa/events.jsonl"), format!("{seen}\n")).unwrap();
        let r = Records::load(&dir).unwrap();
        let w = r.period(T, T + 1000).numbers.waits;
        assert_eq!(w.total_ms, 50 + 30 + 800);
        assert_eq!(w.on, BTreeMap::from([(On::Queue, 50), (On::Ci, 30), (On::Merge, 800), (On::Human, 30)]));
        assert_eq!(w.next, BTreeMap::from([(Next::Here, 50), (Next::Elsewhere, 830)]));
        assert_eq!(w.merge, Span { count: 1, median_ms: 200, total_ms: 200 });
        // マージしたのが、通ったのを見た commit でなければ、数えない
        let other = seen.to_string().replace("\"h\"", "\"other\"");
        std::fs::write(dir.join("tasks/t-aaaaaa/events.jsonl"), other).unwrap();
        assert_eq!(Records::load(&dir).unwrap().period(T, T + 1000).numbers.waits.merge.count, 0);
        assert_eq!((w.lines, r.period(T - DAY, T - 200).numbers.waits.lines), (6, 0));
        // 本体が止まって書き直しが途切れたら、長く待っていたことにしない
        assert_eq!(r.period(T, T + DAY).numbers.waits.on[&On::Merge], LONGEST_MS);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn starts_are_counted_with_what_was_seen() {
        use crate::room::{Event, Kind, Lack, Look, Mac, Numbers};
        let dir = std::env::temp_dir().join(format!("garenne-starts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let look = |load, kinds: &[Kind]| Look {
            numbers: Numbers { mac: Some(Mac { load, free: load as u32, ..Default::default() }), ..Default::default() },
            lacks: kinds.iter().map(|k| Lack { kind: *k, text: "x".into() }).collect(),
        };
        let started = |human| Event::Started { task: "t-a".into(), ticket: None, human, taken: human };
        for (at, ev, l) in [
            (T, started(false), look(1.0, &[])),
            (T, started(true), look(1.0, &[Kind::Cpu])),
            (T, Event::Passed { ticket: None, routine: None, taken: true }, look(1.0, &[Kind::Cpu])),
            (T, Event::Looked { ready: 0 }, look(3.0, &[])),
            (T, Event::Looked { ready: 1 }, look(20.0, &[Kind::Memory, Kind::Memory, Kind::Cpu])),
            (T, Event::Looked { ready: 1 }, look(12.0, &[Kind::Cpu])),
            (T - 1, Event::Looked { ready: 1 }, look(90.0, &[])),
        ] {
            crate::room::record(&dir, at, ev, l).unwrap();
        }
        // 2つ目として始めたタスクの、重い処理だけを数える
        let job = |t: &str, task: &str, weight: &str| json!({ "at_ms": T, "t": t, "task": task, "weight": weight, "waited_ms": 7 });
        let mut r = Records::load(&dir).unwrap();
        r.queue = vec![
            job("ended", "t-a", "heavy"),
            job("left", "t-a", "heavy"),
            job("started", "t-a", "heavy"),
            job("ended", "t-a", "light"),
            job("ended", "t-b", "heavy"),
        ];
        let n = r.period(T, T + 1).numbers.starts;
        assert_eq!((n.started, n.by_human, n.passed, n.looked, n.open), (2, 1, 1, 3, 1));
        assert_eq!((n.taken, n.taken_passed, n.taken_heavy.count, n.taken_heavy.total_ms), (1, 1, 2, 14));
        assert_eq!(n.passed_for, BTreeMap::from([(Kind::Cpu, 1)]));
        assert_eq!(n.lacks, BTreeMap::from([(Kind::Memory, 1), (Kind::Cpu, 2)]));
        assert_eq!((n.seen[LOAD], n.seen[FREE]), ((12.0, 20.0), (12.0, 3.0)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_is_kept_for_every_week() {
        let dir = std::env::temp_dir().join(format!("garenne-stats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kept = || -> Vec<Period> {
            let text = std::fs::read_to_string(dir.join("stats.jsonl")).unwrap();
            text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
        };
        std::fs::create_dir_all(dir.join("tasks")).unwrap();
        std::fs::write(dir.join("tasks/.DS_Store"), "").unwrap();
        let next = keep_weekly(&dir, T).unwrap().unwrap();
        assert_eq!((kept().len(), next > T), (1, true));
        assert_eq!(keep_weekly(&dir, next - 1).unwrap(), Some(next));
        assert_eq!(kept().len(), 1);
        // 3週あいても、週ごとに残す
        keep_weekly(&dir, next + 15 * DAY).unwrap();
        let all = kept();
        assert_eq!(all.len(), 4);
        assert!(all.windows(2).all(|w| w[0].to_ms == w[1].from_ms));
        assert!(all.iter().all(|p| p.v == VERSION && p.to_ms - p.from_ms > 6 * DAY));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

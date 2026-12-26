//! ワークフローを1つのタスクで進めている様子。出来事から組み立て、次にすることを決める(外には触らない)。
//! 実際に段を動かすのは本体(`server/flows.rs`)。
//!
//! 出来事には、次にどの段へ進むかまで書く。読み直すときに定義から計算し直さないので、本体の版が変わって決まりが
//! 変わっても、済んだことの意味は変わらない。定義そのものも、始めたときの中身を記録に写して持つ(途中で定義の
//! ファイルを書き換えても、進めている途中の手順は変わらない)。

use crate::workflow::{Back, Script, StepKind, Workflow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub name: String,
    /// 始めたときの定義(TOML)
    pub def: String,
    /// 今の段
    pub at: String,
    pub status: FlowStatus,
    /// 段ごとの落ちた回数(上限まで落ちたあとに、人が続けると決めたら、その段は 0 に戻す)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failures: BTreeMap<String, u32>,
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
    /// 止まって聞いた回数(聞くことの ID に使う。ワークフローを始め直しても、続きから数える)
    #[serde(default)]
    pub asked: u32,
    /// 段の番か、聞くことを知らせたセッション(いなくなったら、次の宛て先に知らせ直す)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_to: Option<String>,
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
    /// 止まって、答えを待っている
    Asking {
        reason: String,
        /// 段が上限まで落ちた・戻り先が無い(直せば進むものと違い、続けるかの判断が要る)
        #[serde(default)]
        limit: bool,
        told: bool,
    },
    /// 最後まで済んだ
    Done { told: bool },
    /// やめた
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunResult {
    Passed,
    Failed,
    /// 本体が止まった・やめたので、終わりまで動かなかった
    Interrupted,
    /// 流しているあいだに worktree が変わったので、どの commit で通った・落ちたとも言えない
    Void,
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
}

/// 流したコマンドのプロセス(PID と、立った時刻)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proc {
    /// 見張り役
    pub pid: u32,
    pub start: u64,
    /// コマンド(プロセスグループの頭)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<(u32, u64)>,
}

/// 段が終わったあとの行き先
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum FlowEvent {
    Started {
        name: String,
        def: String,
        first: String,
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
        next: Next,
    },
    /// 段を動かす前に、聞くことができた
    Asked {
        reason: String,
    },
    /// 段の番・聞くこと・済んだことを、`to` に知らせた
    Told {
        to: String,
    },
    /// 今の段からやり直す
    Retried,
    Stopped,
}

/// 出来事を当てる
pub fn apply(flow: &mut Option<Flow>, at_ms: u64, ev: FlowEvent) {
    if let FlowEvent::Started { name, def, first } = ev {
        let base = flow.as_ref().map_or(0, |f| f.next_run() - 1);
        let proc = flow.as_ref().and_then(|f| f.proc);
        let asked = flow.as_ref().map_or(0, |f| f.asked);
        *flow = Some(Flow {
            name,
            def,
            at: first,
            status: FlowStatus::Ready,
            failures: BTreeMap::new(),
            base,
            proc,
            cut: 0,
            asked,
            told_to: None,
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
            });
            f.status = FlowStatus::Running { run: n };
        }
        FlowEvent::Proc { proc } => f.proc = Some(proc),
        FlowEvent::Ended { n, result, head, exit, output, note, next } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                r.ended_ms = Some(at_ms);
                r.result = Some(result);
                r.exit = exit;
                r.output = output;
                r.note = note;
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
            f.status = match next {
                Next::Step { step } => {
                    f.at = step;
                    FlowStatus::Ready
                }
                Next::Ask { reason, limit } => {
                    f.asked += 1;
                    FlowStatus::Asking { reason, limit, told: false }
                }
                Next::Finish => FlowStatus::Done { told: false },
            };
        }
        FlowEvent::Asked { reason } => {
            interrupt(f);
            f.asked += 1;
            f.status = FlowStatus::Asking { reason, limit: false, told: false };
        }
        FlowEvent::Told { to } => {
            f.told_to = Some(to);
            if let FlowStatus::Asking { told, .. } | FlowStatus::Done { told } = &mut f.status {
                *told = true;
            }
        }
        FlowEvent::Retried => {
            // コミットし忘れなどで止まったものは、直してやり直しても数えたままにする(気付かないうちに上限が延びないように)
            if matches!(f.status, FlowStatus::Asking { limit: true, .. }) {
                f.failures.remove(&f.at);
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

/// 同じ段がこの回数だけ続けて途中で止まったら、流し直さずに聞く
const MAX_CUT: u32 = 3;

/// 本体が次にすること
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// エージェントの段を始める(リードに知らせて、`garenne task flow done` を待つ)
    Agent,
    /// コマンドを流す
    Script(Vec<String>),
    /// 止まったこと・済んだことを知らせる
    Tell,
    /// 進めない(聞く)
    Ask(String),
}

impl Flow {
    /// 終わっていない(済んだ・やめたのどちらでもない)
    pub fn active(&self) -> bool {
        !matches!(self.status, FlowStatus::Done { .. } | FlowStatus::Stopped)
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

    /// すぐ前の段が落ちていれば、その出力の見方
    pub fn log_hint(&self, id: &str) -> String {
        use RunResult::{Failed, Void};
        match self.runs.iter().rev().find(|r| r.result.is_some()) {
            Some(r) if r.result == Some(Failed) || (r.result == Some(Void) && r.exit != Some(0)) => {
                let why = r.exit.map(|c| format!("終了コード {c}")).or(r.note.clone()).unwrap_or_default();
                format!(
                    "前に流した段 {} が落ちた({why})。出力は `garenne task flow log {} --task {id}` で見る。",
                    r.step, r.n
                )
            }
            _ => String::new(),
        }
    }

    /// 知らせた相手が動くのを待っている(エージェントの段か、聞いたことの答え)
    pub fn waiting(&self) -> bool {
        match self.status {
            FlowStatus::Asking { told, .. } => told,
            FlowStatus::Running { .. } => self.agent().is_some(),
            _ => false,
        }
    }

    /// 次にすること。待つだけなら None
    pub fn action(&self) -> Option<Action> {
        match &self.status {
            FlowStatus::Asking { told: false, .. } | FlowStatus::Done { told: false } => return Some(Action::Tell),
            FlowStatus::Asking { .. } | FlowStatus::Done { .. } | FlowStatus::Stopped => return None,
            FlowStatus::Ready | FlowStatus::Running { .. } => {}
        }
        let wf = match crate::workflow::parse(&self.def) {
            Ok(w) => w,
            Err(e) => return Some(Action::Ask(format!("始めたときの定義を、今の garenne では使えない: {e:#}"))),
        };
        let Some(step) = wf.steps.iter().find(|s| s.id == self.at) else {
            return Some(Action::Ask(format!("定義に段 {} が無い", self.at)));
        };
        match &step.kind {
            // 始めてあれば、`flow done` を待つ(本体を立て直しても、エージェントは持ち手の中で動き続けている)
            StepKind::Agent { .. } => (self.status == FlowStatus::Ready).then_some(Action::Agent),
            // 動かしている印が残っていれば、前の本体が流していたもの。流し直すが、続けて途切れるなら聞く
            StepKind::Script { script: Script::Run(_), .. }
                if matches!(self.status, FlowStatus::Running { .. }) && self.cut + 1 >= MAX_CUT =>
            {
                Some(Action::Ask(format!(
                    "段 {} を流しているあいだに、本体が続けて {MAX_CUT} 回止まった(段のコマンドが本体を止めていないか)",
                    self.at
                )))
            }
            StepKind::Script { script: Script::Run(argv), .. } => Some(Action::Script(argv.clone())),
            _ => Some(Action::Ask(format!("段 {} の種類は、まだ動かせない", self.at))),
        }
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
    wf.steps
        .iter()
        .filter(|s| !matches!(s.kind, StepKind::Agent { .. } | StepKind::Script { script: Script::Run(_), .. }))
        .map(|s| s.id.as_str())
        .collect()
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
            self.ev(FlowEvent::Ended { n, result, head: None, exit: None, output: None, note: None, next });
        }
    }

    fn started() -> Sim {
        let mut s = Sim(None);
        s.ev(FlowEvent::Started { name: "x".into(), def: DEF.into(), first: "impl".into() });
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
            matches!(&s.f().status, FlowStatus::Asking { reason, limit: true, told: false } if reason.contains("2 回落ちた"))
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
        t.ev(FlowEvent::Asked { reason: "コミットしていない".into() });
        t.ev(FlowEvent::Retried);
        assert_eq!(t.f().failures.get("test"), Some(&1));
        // 流し直さずに聞くときも、動かしているままに見せない
        s.ev(FlowEvent::Asked { reason: "x".into() });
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
        let Some(Action::Ask(reason)) = s.f().action() else { panic!("{:?}", s.f().action()) };
        s.ev(FlowEvent::Asked { reason });
        // やり直しを頼まれたら、数え直す
        s.ev(FlowEvent::Retried);
        s.run();
        assert!(matches!(s.f().action(), Some(Action::Script(_))));
    }

    #[test]
    fn stopping_ends_the_flow() {
        let mut s = started();
        s.run();
        let proc = Proc { pid: 7, start: 1, cmd: Some((8, 2)) };
        s.ev(FlowEvent::Proc { proc });
        s.ev(FlowEvent::Stopped);
        assert_eq!((s.f().action(), s.f().active()), (None, false));
        assert_eq!(s.f().runs[0].result, Some(RunResult::Interrupted));
        // 始め直しても、番号は続きから。前のコマンドも忘れない
        s.ev(FlowEvent::Started { name: "x".into(), def: DEF.into(), first: "impl".into() });
        assert_eq!((s.f().runs.len(), s.f().proc, s.run()), (0, Some(proc), 2));
    }

    #[test]
    fn a_definition_that_no_longer_reads_asks() {
        let mut s = Sim(None);
        s.ev(FlowEvent::Started { name: "x".into(), def: "nai".into(), first: "a".into() });
        assert!(matches!(s.f().action(), Some(Action::Ask(_))));
    }
}

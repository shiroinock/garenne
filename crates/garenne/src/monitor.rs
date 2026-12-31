//! 右下の「重い処理」を押すと開くリソースモニターに見せるもの。重さの記録([`crate::load`])と、列([`crate::queue`])から作る。

use crate::load::{Owner, Sample, Top, Work};
use crate::queue::{Done, JobView, QueueView};
use crate::session::Role;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 見せる長さ
pub const SPAN_MS: u64 = 60 * 60_000;
/// 点の数の上限(グラフの幅より細かくしても見えない)
const POINTS: usize = 240;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, JsonSchema)]
pub struct Monitor {
    /// 本体の時計で、作った時刻
    pub now_ms: u64,
    /// コアの数。負荷がこれを大きく超えると、重く感じる(記録がまだ無ければ 0)
    pub cores: u32,
    /// メモリの圧力(1 ふつう・2 注意・4 危ない。記録がまだ無ければ 0)
    pub pressure: u32,
    /// 重さの移り変わり(古いものから)
    pub points: Vec<LoadPoint>,
    /// 列で流していたものが、動いていた時間(古いものから。いま動いているものも)
    pub bands: Vec<LoadBand>,
    /// 続けて重かったところの、いちばん高いとき
    pub spikes: Vec<LoadSpike>,
    /// いま重いもの(CPU の多い順)と、それを見た時刻
    pub tops: Vec<LoadTop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tops_ms: Option<u64>,
    /// 重い処理の列(動いているもの、流す順の待っているもの)
    pub running: Vec<QueueItem>,
    pub waiting: Vec<QueueItem>,
    /// 列の設定が使えない、など
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, JsonSchema)]
pub struct LoadPoint {
    pub at_ms: u64,
    /// 1分の平均の負荷
    pub load: f64,
    /// 全部のコアのうち、使っている割合(%)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<u32>,
    /// 使っているメモリの割合(%)
    pub memory: u32,
    pub swap_mb: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct LoadBand {
    pub start_ms: u64,
    /// まだ動いていれば無し
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    /// 重いものか(軽いものは、薄く見せる)
    pub heavy: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, JsonSchema)]
pub struct LoadSpike {
    pub at_ms: u64,
    pub load: f64,
    pub tops: Vec<LoadTop>,
}

/// 重さの持ち主の種類(印を選ぶため)
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoadKind {
    /// 列で流しているものと、ワークフローの段
    Work,
    /// エージェントのセッション
    Session,
    Simulator,
    System,
    App,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct LoadTop {
    pub kind: LoadKind,
    /// 仕事の題か、アプリの名前
    pub name: String,
    /// 何をしているか(コマンド・段の名前など)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// 1コアを使い切ると 100
    pub cpu: u32,
    pub memory_mb: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct QueueItem {
    pub id: u64,
    /// 仕事の題か、頼んだもの(「メインエージェント」など)
    pub name: String,
    pub cmd: String,
    pub heavy: bool,
    /// ワークフローの段(ここからは、取り下げることも止めることもできない)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub step: bool,
    pub queued_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    /// 流し始める時刻の見込み(待っているものだけ。分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_ms: Option<u64>,
    /// 終わる時刻の見込み(分からないか、いつもより長引いていれば無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_ms: Option<u64>,
    /// 動いていて、いつもより長引いている
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
}

/// 長いコマンドは、画面に出る分だけにする
fn cut(s: &str) -> String {
    let s = crate::visible_line(s);
    let short: String = s.chars().take(200).collect();
    if short.len() < s.len() { format!("{short}…") } else { short }
}

/// タスクの、短い呼び名(無いものは入っていない)
pub type Names = std::collections::BTreeMap<String, String>;

fn top(t: &Top, names: &Names) -> LoadTop {
    let name = |w: &Work| crate::visible_line(names.get(&w.id).unwrap_or(&w.title));
    let title = |w: &Option<Work>| w.as_ref().map(name);
    let (kind, name, what) = match &t.owner {
        Owner::Job { cmd, task, .. } => match title(task) {
            Some(n) => (LoadKind::Work, n, Some(cut(cmd))),
            None => (LoadKind::Work, cut(cmd), None),
        },
        Owner::Step { step, task } => (LoadKind::Work, name(task), Some(format!("ワークフローの段 {step}"))),
        Owner::Session { task, .. } => match title(task) {
            Some(n) => (LoadKind::Session, n, Some("エージェント".into())),
            None => (LoadKind::Session, "タスクの外のエージェント".into(), None),
        },
        Owner::Nix => (LoadKind::Work, "Nix のビルド".into(), Some("どの仕事のものか分からない".into())),
        Owner::Simulator { task } => {
            let by = title(task).map(|n| format!("使っていた仕事「{n}」"));
            (LoadKind::Simulator, "iPhone のシミュレータ".into(), by)
        }
        Owner::System { top } => {
            let what = (!top.is_empty()).then(|| crate::visible_line(&top.join("・")));
            (LoadKind::System, if cfg!(target_os = "macos") { "macOS" } else { "OS" }.into(), what)
        }
        Owner::App { name } => (LoadKind::App, crate::visible_line(name), None),
    };
    LoadTop { kind, name, what, cpu: t.cpu, memory_mb: t.memory_mb }
}

/// 点を間引く。山が消えないように、どの数字も、まとめる中でいちばん高い値を残す(時刻は、負荷がいちばん高いとき)。いまの値として
/// 見せるので、最後のものはそのまま残す
fn thin(all: &[Sample]) -> Vec<LoadPoint> {
    let memory = |s: &Sample| 100u32.saturating_sub(s.free);
    let point = |c: &[Sample]| {
        let top = c.iter().max_by(|a, b| a.load.total_cmp(&b.load))?;
        Some(LoadPoint {
            at_ms: top.at_ms,
            load: top.load,
            cpu: c.iter().filter_map(|s| s.cpu).max(),
            memory: c.iter().map(memory).max()?,
            swap_mb: c.iter().map(|s| s.swap_mb).max()?,
        })
    };
    let Some((last, before)) = all.split_last() else { return Vec::new() };
    let every = before.len().div_ceil(POINTS - 1).max(1);
    before.chunks(every).chain([std::slice::from_ref(last)]).filter_map(point).collect()
}

/// 続けて跳ねているあいだは、いちばん高いところだけ
pub fn spikes(all: &[Sample]) -> Vec<&Sample> {
    let mut out: Vec<&Sample> = Vec::new();
    let mut on = false;
    for s in all {
        match out.last_mut() {
            Some(top) if on && s.spike => {
                if s.load > top.load {
                    *top = s
                }
            }
            _ if s.spike => out.push(s),
            _ => {}
        }
        on = s.spike;
    }
    out
}

fn item(j: &JobView, now: u64) -> QueueItem {
    let name = match (&j.title, j.role, &j.job.by) {
        (Some(t), ..) => crate::visible_line(t),
        (None, Some(Role::Desk), _) => "メインエージェント".into(),
        (None, _, Some(_)) => "タスクの外のエージェント".into(),
        (None, _, None) => "人".into(),
    };
    QueueItem {
        id: j.job.id,
        name,
        cmd: cut(&j.job.cmd),
        heavy: j.job.weight == crate::queue::Weight::Heavy,
        step: j.job.proc.is_none(),
        queued_ms: j.job.queued_ms,
        started_ms: j.job.started_ms,
        starts_ms: j.eta_ms.map(|e| now + e),
        ends_ms: j.ends_ms,
        late: j.job.started_ms.is_some() && j.usual_ms.is_some() && j.ends_ms.is_none(),
    }
}

/// `samples` と `done`(終わったもの)は、見せる長さの分
pub fn make(samples: &[Sample], done: &[Done], queue: &QueueView, names: &Names, now: u64) -> Monitor {
    let latest = samples.iter().rev().find(|s| !s.tops.is_empty());
    let mut bands: Vec<LoadBand> = done
        .iter()
        .map(|d| LoadBand { start_ms: d.start_ms, end_ms: Some(d.end_ms), heavy: d.heavy })
        .chain(queue.running.iter().filter(|j| j.job.is_here()).filter_map(|j| {
            let heavy = j.job.weight == crate::queue::Weight::Heavy;
            Some(LoadBand { start_ms: j.job.started_ms?, end_ms: None, heavy })
        }))
        .collect();
    bands.sort_by_key(|b| b.start_ms);
    Monitor {
        now_ms: now,
        cores: samples.last().map_or(0, |s| s.cores),
        pressure: samples.last().map_or(0, |s| s.pressure),
        points: thin(samples),
        bands,
        spikes: spikes(samples)
            .into_iter()
            .map(|s| LoadSpike { at_ms: s.at_ms, load: s.load, tops: s.tops.iter().map(|t| top(t, names)).collect() })
            .collect(),
        tops: latest.map(|s| s.tops.iter().map(|t| top(t, names)).collect()).unwrap_or_default(),
        tops_ms: latest.map(|s| s.at_ms),
        running: queue.running.iter().map(|j| item(j, now)).collect(),
        waiting: queue.waiting.iter().map(|j| item(j, now)).collect(),
        warning: queue.warning.as_deref().map(crate::visible),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::Keeper;
    use crate::room::Mac;

    #[test]
    fn a_spike_survives_thinning_and_carries_its_tops() {
        let mac = Mac { cores: 8, free: 30, ..Default::default() };
        let mut k = Keeper::default();
        let work = Some(Work { id: "t-a".into(), title: "題\nの続き".into() });
        let owner = Owner::Job { id: 1, cmd: "nix build".into(), task: work.clone() };
        let samples: Vec<Sample> = (0..1000u64)
            .map(|i| {
                let load = if (500..505).contains(&i) { 90.0 + i as f64 } else { 5.0 };
                let owner = if i < 900 { owner.clone() } else { Owner::Simulator { task: work.clone() } };
                k.line(i * 10_000, load, Some(50), &mac, vec![Top { owner, cpu: 310, memory_mb: 9, procs: 3 }], 0)
            })
            .collect();
        let done = [Done { start_ms: 5, end_ms: 9, heavy: true }];
        let m = make(&samples, &done, &QueueView::default(), &Names::from([("t-a".into(), "短い".into())]), 10_000_000);
        assert!(m.points.len() <= POINTS && m.points.iter().any(|p| p.load == 594.0), "{}", m.points.len());
        assert_eq!((m.cores, m.points[0].memory), (8, 70));
        assert_eq!(m.points.last().unwrap().at_ms, 9_990_000);
        assert_eq!(m.spikes[0].at_ms, 5_040_000);
        // 負荷の低いほうにだけある CPU の山も残る
        let cpu = |i: u64| if i == 501 { 99 } else { 20 };
        let all: Vec<Sample> =
            (0..1000).map(|i| k.line(i * 10_000, 5.0 - (i % 5) as f64, Some(cpu(i)), &mac, Vec::new(), 0)).collect();
        assert!(thin(&all).iter().any(|p| p.cpu == Some(99)));
        assert_eq!((m.spikes.len(), m.spikes[0].load), (1, 594.0));
        let t = &m.spikes[0].tops[0];
        assert_eq!((t.kind, t.what.as_deref()), (LoadKind::Work, Some("nix build")));
        assert_eq!(t.name, "短い");
        let long = make(&samples, &done, &QueueView::default(), &Names::new(), 10_000_000);
        let long = &long.spikes[0].tops[0].name;
        assert!(long.contains("題") && !long.contains('\n'), "{long}");
        assert_eq!(m.tops[0].kind, LoadKind::Simulator);
        assert_eq!(m.bands, [LoadBand { start_ms: 5, end_ms: Some(9), heavy: true }]);
        let none = make(&[], &[], &QueueView::default(), &Names::new(), 1);
        assert_eq!((none.cores, none.points.len(), none.tops_ms), (0, 0, None));
    }
}

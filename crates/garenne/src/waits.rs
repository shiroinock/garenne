//! リードが手を止めているあいだ、何を待っているかの記録(`<データの置き場>/waits.jsonl`)。
//!
//! 待ちを減らす直しの前と後を、`garenne stats` で比べるためのもの。待っているものは1つとは限らないので、重なりはどれも残す。
//! 変わったときと、続いているあいだは決まった間ごとに1行書く。

use crate::store::append_json;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

const LINE_VERSION: u32 = 1;

/// 続いているあいだに、書き直す間
pub const KEEP_MS: u64 = 10 * 60_000;

/// 見る間の上限(書き直しが、1行の長さの上限に間に合うように)
pub const MAX_POLL_MS: u64 = 5 * 60_000;

/// 1行を、これより長くは延ばさない(書き直しが途切れたら、本体がいなかったとみなす)
pub const LONGEST_MS: u64 = 15 * 60_000;

/// 待っているもの
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum On {
    /// 重い処理の列の順番
    Queue,
    /// 動いている検査(列で流したものと、ワークフローの段)
    Check,
    Ci,
    /// CI の通った PR のマージ
    Merge,
    /// 人の答えか許し
    Human,
    /// 窓口か、親のタスクのリードの答え
    Desk,
    /// 上のどれでもない(手が空いている)
    Nothing,
}

impl On {
    pub fn label(self) -> &'static str {
        match self {
            On::Queue => "列の順番",
            On::Check => "動いている検査",
            On::Ci => "CI",
            On::Merge => "マージ",
            On::Human => "人",
            On::Desk => "メインエージェント(か親のタスクリード)の答え",
            On::Nothing => "待つものが見当たらない",
        }
    }
}

/// 待っているあいだに渡せたチケット(どのリードにも渡していない、未着手のもの)が、どこにあったか
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    /// 同じリポジトリにある
    Here,
    /// ほかのリポジトリにだけある
    Elsewhere,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Line {
    v: u32,
    pub at_ms: u64,
    #[serde(flatten)]
    pub ev: Event,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    /// タスクのリードが待っているもの。空なら、手を動かしている(か、リードがいない)
    Waiting {
        task: String,
        on: BTreeSet<On>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<Next>,
    },
    /// 開いている PR の CI が、commit `head` でどれも通ったのを見た(マージできるようになった)
    Ready { task: String, n: u32, head: String },
    /// PR の CI が終わったのを見た(同じ回は、1度だけ書く)。`mark` は、どの commit のどの回か
    CiEnded { url: String, end: CiEnd, mark: String },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CiEnd {
    Passed,
    /// 通ったが、GitHub がマージを止めている(承認か、まだ付いていない検査を待っている)
    Blocked,
    Failed,
}

/// PR ごとの、最後に書いた CI の終わりの印
pub fn last_ends(data: &Path) -> Result<HashMap<String, String>> {
    let text = crate::store::read_only(&data.join("waits.jsonl"))?.unwrap_or_default();
    let ended = |l: Line| if let Event::CiEnded { url, mark, .. } = l.ev { Some((url, mark)) } else { None };
    Ok(text.split(|&c| c == b'\n').filter_map(|l| ended(serde_json::from_slice(l).ok()?)).collect())
}

/// 記録から、CI の終わりを読み出す([`crate::since`])
pub(crate) fn facts(raw: &[u8]) -> Vec<crate::since::Fact> {
    use crate::since::{Did, Fact, Thing};
    let mut out = Vec::new();
    for (line, l) in crate::since::rows::<Line>("waits", raw, LINE_VERSION, &mut out) {
        let (url, end) = match l.ev {
            Event::CiEnded { url, end, .. } => (url, end),
            // `Ready` は、同じことの、マージできるようになった側の記録
            Event::Waiting { .. } | Event::Ready { .. } => continue,
        };
        let did = match end {
            CiEnd::Passed => Did::CiPassed,
            CiEnd::Blocked => Did::CiBlocked,
            CiEnd::Failed => Did::CiFailed,
        };
        out.push(Fact {
            line,
            at_ms: l.at_ms,
            thing: Thing::Pr(url),
            did,
            title: String::new(),
            note: None,
            within: Default::default(),
        });
    }
    out
}

pub fn record(data: &Path, at_ms: u64, ev: Event) -> Result<()> {
    append_json(&data.join("waits.jsonl"), &Line { v: LINE_VERSION, at_ms, ev })
}

/// タスクごとの、最後に書いた待ち(時刻・待っているもの・渡せたチケット)。途中で切れた行があれば、ここで直す
pub fn last(data: &Path) -> Result<HashMap<String, (u64, BTreeSet<On>, Option<Next>)>> {
    let mut out = HashMap::new();
    let text = crate::store::read_repaired(&data.join("waits.jsonl"))?.unwrap_or_default();
    for l in text.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice::<Line>(l).ok()) {
        if let Event::Waiting { task, on, next } = l.ev {
            out.insert(task, (l.at_ms, on, next));
        }
    }
    Ok(out)
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

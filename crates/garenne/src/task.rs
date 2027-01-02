//! タスクの記録。タスクごとに `tasks/<ID>/events.jsonl` へ出来事を1行ずつ追記する。書くのは本体だけ
//! (設計の文書の「8. タスクと積み上がる場所」の「保存」)。本体は立ち上がるときにすべてを読み直してメモリに持つ。

use crate::store::{append_json, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// タスクの中のセッションに、タスクの ID を渡す環境変数
pub const TASK_ENV: &str = "GARENNE_TASK_ID";

/// 1人のリードが持てるタスクの数(元の仕事と、待っているあいだに進める仕事)
const MAX_HELD: usize = 2;

/// 記録の版。行ごとに入れる
const LINE_VERSION: u32 = 1;

/// タスクのいまの姿(記録を読み直して組み立てる)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRec {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 元のチェックアウトの場所
    pub repo: String,
    /// 枝分かれのもとのブランチ(`main` など)と、実際に分けた元(`origin/main` など)
    pub base: String,
    pub start: String,
    pub branch: String,
    /// worktree の枠の場所
    pub worktree: String,
    /// 立てたときの、push する先の GitHub のリポジトリ(前の版で立てたものと、GitHub でないものは無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// 頼んだタスク(子のタスクのとき)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// 頼んだセッション(人なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub created_ms: u64,
    /// リードのセッション
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// 会話が移って、タスクリードでなくなったセッション(記録には書かず、タスクリードが替わった行から読み取る)
    #[serde(skip)]
    pub past_leads: Vec<String>,
    /// タスクの中のセッション(リードを含む)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// 終わった(枠は空き、次のタスクが使い回せる)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// 終わった理由(リードを立てられなかった、など)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_reason: Option<String>,
    /// 終わった時刻(記録の行から分かるので、書かない)
    #[serde(skip)]
    pub closed_ms: Option<u64>,
    /// 出す予定の PR(番号の順)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<PlannedPr>,
    /// PR を出さないタスクで、リードか人が完了と決めた
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// 残った変更を捨ててよいと人が答えたときの、worktree の様子の印(様子が変われば、答えは効かない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discarded: Option<String>,
    /// このタスクで決めたこと(決めた順)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decision>,
    /// 進めているワークフロー(いちばん新しく始めたもの)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<crate::flow::Flow>,
    /// その前に進めたワークフロー(古いものから。記録の行から分かるので、書かない)
    #[serde(skip)]
    pub past_flows: Vec<std::sync::Arc<crate::flow::Flow>>,
    /// 人への質問に、リード(いなければ窓口)が書いた文(質問ごとに1つ)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worded: Vec<Worded>,
    /// 片付けようとして見つかった、マージされていない変更(いちばん新しく見つけたもの)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    /// 片付けを頼まれて聞いたことに、捨ててよいと答えた(片付けるつもりだと分かっている。残った変更が消えたり
    /// 変わったりしても覚えておき、続けると分かったら忘れる)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clean_agreed: bool,
    /// 残った変更を聞いた回数
    #[serde(default)]
    pub left_asked: u32,
    /// 聞いたことへの答え(答えた順)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<crate::ask::Answer>,
    /// 人に聞く前に待つこと(付けた順。済んだものも残す)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<Hold>,
    /// 人が、選ばずに文で答えたこと(質問ごとに、いちばん新しいもの)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heard: Vec<Heard>,
    /// 人が、マージに許す以外の答えをしたこと:許しを待つ質問に許す以外を答えた・どの質問にでも言葉を添えた・人がワークフローを
    /// やめた。前にもらったマージの許しは、そのとき取り消す。マージの質問に出し、その PR がマージされたら消す
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_merge: Option<Refused>,
    /// レビューが、マージの前に人に聞いたほうがよいとしたわけ。AI は足せるだけで、消せない:ワークフローを始め直しても残し、使わなかった
    /// 答えのものも積み、この PR のものと言い切れなくても見せる。その PR がマージされたら消す
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raised: Vec<Concern>,
    /// ワークフローが、上限まで落ちて止まったこと(古いものから。同じことをまた聞いているのかを、人に見せるため)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stops: Vec<Stop>,
    /// 人が中断すると決めた(続きから始めたら消す)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<Paused>,
}

/// 人が決めた、タスクの中断
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Paused {
    pub at_ms: u64,
    /// 頼んだセッション(人なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// セッションが頼んだときの、もとになった人の言葉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human: Option<String>,
}

/// 人が、マージに口を出したこと
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    /// 人がしたこと・言ったこと(古いものから。消さずに全部)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub said: Vec<String>,
    /// そのあとで、念のため許しを取り消したわけ(最新のものだけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// 最後に見せた、離れたチケットの様子
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tickets: Option<String>,
    /// そのあとで、マージしてよいと言った commit
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<String>,
}

/// マージに口を出したものが、何か
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpokeBy {
    /// 人がしたこと・言ったこと
    #[default]
    Human,
    /// 念のため許しを取り消したわけ
    Recall,
    /// 離れたチケットの、いまの様子(離れたものが無くなれば、空)
    Tickets,
}

impl Refused {
    /// `head` のマージを聞くときに見せる文
    pub fn shown(&self, head: &str) -> String {
        let then = match &self.allowed {
            None => "まだマージしてよいとは言っていない".to_string(),
            Some(h) if h == head => "この中身を、マージしてよいと言った".into(),
            Some(h) => {
                format!("前の中身({})は、マージしてよいと言った。それから中身が変わった", h.get(..7).unwrap_or(h))
            }
        };
        let all: Vec<&str> = self.said.iter().chain(&self.why).chain(&self.tickets).map(String::as_str).collect();
        format!("{}。そのあと、{then}", all.join("・"))
    }
}

/// 人が、選ばずに文で答えたこと
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub ask: String,
    pub text: String,
    pub at_ms: u64,
    /// そのときの commit(そのあと何があったかを言えるように。読めなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// リードか窓口が、人に出し直した
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub back: bool,
    /// そのとき添えた返事(見立てを持てる質問では、そちらに出す)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

/// 上限まで落ちて止まったこと
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    pub ask: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    pub step: String,
    /// 何で止まったか(分からなければ空)
    pub what: String,
    /// そのあとどうなったか(まだなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<StopEnd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopEnd {
    /// 直して、その段を通った
    Fixed,
    /// 人が、通っていないまま進めると決めた
    Waived,
    /// 通らないまま、作業の流れをやめた
    Quit,
}

/// 人に聞く前に待つこと(「スクショの確認」など)。済むまで、本体がこのタスクについて聞くことを、人に出さない
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    /// タスクの中の番号(1 から)
    pub n: u32,
    pub why: String,
    /// 付けたセッション(人なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<HoldDone>,
}

/// 待つことが済んだ記録
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HoldDone {
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// 済ませたときの worktree の commit(どの中身を確かめたのか)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// 確かめた結果(画像の場所も書ける)。このあとのマージの質問に添える
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 人への質問の、リードが書いた文。題と本文の頭に出し、事実と選択肢は本体のものを出す
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Worded {
    pub ask: String,
    /// 題(何を決めてほしいか)
    pub question: String,
    /// 短い説明(人にとって何が変わるか・何が大丈夫で何がまだか)
    pub body: String,
}

impl Worded {
    /// そのチケットを覚えていない人が、いきなり読んで分かる形か(長さと、内輪の言葉)。`tickets` は、チケットの題
    fn check(&self, t: &TaskRec, tickets: &[String]) -> Result<()> {
        for (what, s, max) in [("題", &self.question, 100), ("説明", &self.body, 400)] {
            let n = s.chars().count();
            if n == 0 || n > max || s.chars().any(|c| c.is_control() && c != '\n') {
                bail!("{what}は、制御文字を含まない 1〜{max} 文字にする(今は {n} 文字)");
            }
        }
        if self.question.contains('\n') {
            bail!("題は1行にする");
        }
        let flow = t.flow.as_ref();
        let titles =
            t.prs.iter().map(|p| p.title.as_str()).chain([t.title.as_str()]).chain(tickets.iter().map(String::as_str));
        let ids = [Some(t.id.as_str()), flow.and_then(|f| f.ticket.as_deref())].into_iter().flatten();
        let inner = ["ワークフロー", "tk-", "commit", "worktree", "garenne task"].into_iter();
        // 短い題は、ふつうの言葉と重なりうるので見ない
        let words = titles.filter(|s| s.chars().count() >= 8).chain(ids).chain(inner);
        if let Some(w) = words.into_iter().find(|w| self.question.contains(w) || self.body.contains(w)) {
            bail!("「{w}」は、そのチケットを覚えていない人には分からない。人の目に見える言葉で書き直す");
        }
        // 段の名前(verify など)。英字の言葉の一部なら、別の言葉とみる
        let steps = flow.and_then(|f| crate::workflow::parse(&f.def).ok()).map(|w| w.steps).unwrap_or_default();
        let named = |s: &str, id: &str| {
            let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            s.match_indices(id)
                .any(|(i, _)| !part(s[..i].chars().next_back()) && !part(s[i + id.len()..].chars().next()))
        };
        if let Some(s) = steps.iter().find(|s| named(&self.question, &s.id) || named(&self.body, &s.id)) {
            bail!("「{}」は、中の段の名前で、人には分からない。何をしているところかを書く", s.id);
        }
        Ok(())
    }
}

/// 片付けを止めている、マージされていない変更
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Left {
    /// 何回目に聞いたものか(聞くことの ID に使う)
    pub asked: u32,
    /// worktree の様子の印
    pub digest: String,
    pub items: Vec<String>,
    /// 見つけた時刻と、同じ顔ぶれのまま中身だけが変わって聞き直した回数
    pub at_ms: u64,
    #[serde(default)]
    pub same: u32,
    /// 残すと答えた(様子が変わるまで、聞き直さない)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
    /// 捨ててよさそうだと、人に上げたときの見立て(様子が変われば、見直して上げ直す)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised: Option<String>,
}

/// 残った変更の顔ぶれが同じまま、中身だけが変わり続けるときに、聞き直す間(裏で書かれ続けるログなどで、見張りの
/// たびに聞かないように。1度目の変化はすぐ聞き直す)
const LEFT_AGAIN_MS: u64 = 60 * 60 * 1000;

/// 答えた人と、答えているつもりのもの
#[derive(Debug, Clone, Default)]
pub struct Answering {
    pub by: Option<String>,
    /// 聞くことの ID。今聞いているものと違えば断る(無ければ、今聞いているものに答える)
    pub ask: Option<String>,
    /// 人が画面で答えた
    pub screen: bool,
    /// 画面で添えたひとこと
    pub note: Option<String>,
    /// 人に言われたこと
    pub said: Option<String>,
    /// 窓口が、直し終えたものをやり直すだけだと、本体が確かめた(人の言葉は要らない)
    pub fixed: bool,
}

/// 決定(設計の文書の「8. タスクと積み上がる場所」の「決定を残す」)。決めたのはセッション(リードか窓口)で、
/// 人の決定は画面の入り口からだけ記録する(画面の入り口は、まだ無い)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Decision {
    /// 決定の ID(`d-` に英小文字と数字)
    pub id: String,
    /// 決めたことの要約
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 決めたセッションと、そのときの役
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// 任せる範囲の表のどれに当たるか(名前のまま。あとの版で増えた種類があっても、決定を読めるように)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub at_ms: u64,
}

/// プロジェクトの索引の1行(タスクの記録から作り直せる)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct IndexedDecision {
    pub v: u32,
    pub task: String,
    pub project: String,
    #[serde(flatten)]
    pub decision: Decision,
}

/// 出す予定の PR の状態(設計の文書の「3.」の「束ね役を本体にした理由」、`spec/task_cleanup.qnt`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    /// まだ作っていない
    NotCreated,
    Open,
    Merged,
    /// マージされずに閉じた。置き換えるか取りやめるかの答えを待つ
    Closed,
    /// 置き換えた(置き換え先を、出す予定に足した)
    Superseded,
    /// 取りやめた
    Cancelled,
}

impl PrState {
    /// 終わりの状態(片付けを止めない)
    pub fn terminal(self) -> bool {
        matches!(self, PrState::Merged | PrState::Superseded | PrState::Cancelled)
    }
}

/// 出す予定の PR
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedPr {
    /// タスクの中の番号(1 から)
    pub n: u32,
    pub title: String,
    /// リードが書いた本文(本体が PR を作るときに使う)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub state: PrState,
    /// GitHub の PR(作ったら結び付ける)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 最後に見た PR の head の commit
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// 置き換えた元の PR の番号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<u32>,
    /// 上に積んだ、同じタスクの下の PR の番号。下がマージされたら、本体が取り込みを GitHub に頼む
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<u32>,
    /// どのチケットのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// 一緒に片付けるチケット(1本の PR が、何枚かを片付けるとき)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// このあとも、チケットの PR が続くか。続かない(最後)なら、マージされたら本体がチケットを済みにする(前の版の記録には無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<bool>,
    /// 予定に足した時刻・PR を出した時刻と、マージした・閉じた・取りやめた時刻(記録の行から分かるので、書かない)
    #[serde(skip)]
    pub planned_ms: u64,
    #[serde(skip)]
    pub opened_ms: Option<u64>,
    #[serde(skip)]
    pub settled_ms: Option<u64>,
}

/// PR が、どのチケットのもので、最後か
#[derive(Debug, Clone, Default)]
pub struct For {
    pub ticket: Option<String>,
    pub also: Vec<String>,
    pub more: Option<bool>,
}

/// PR を `on` の上に積んでよいか
fn check_lower(t: &TaskRec, on: Option<u32>) -> Result<()> {
    let gone = |p: &PlannedPr| matches!(p.state, PrState::Superseded | PrState::Cancelled);
    if let Some(m) = on
        && t.prs.iter().find(|p| p.n == m).is_none_or(gone)
    {
        bail!("積む先の PR {m} が、このタスクの予定に無いか、置き換えたか取りやめたもの");
    }
    Ok(())
}

impl PlannedPr {
    /// チケット `id` のものと書いてあるか
    pub fn is_for(&self, id: &str) -> bool {
        self.ticket.as_deref() == Some(id) || self.also.iter().any(|a| a == id)
    }

    fn turn(&mut self, state: PrState, at_ms: u64) {
        if state != PrState::NotCreated && self.url.is_some() {
            self.opened_ms.get_or_insert(at_ms);
        }
        if state != self.state {
            self.settled_ms = (state.terminal() || state == PrState::Closed).then_some(at_ms);
        }
        self.state = state;
    }
}

/// タスクを作ったときに残すもの
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Created {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub repo: String,
    pub base: String,
    pub start: String,
    pub branch: String,
    pub worktree: String,
    /// push する先の GitHub のリポジトリ(GitHub でないか、分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line<E> {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: E,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Created(Created),
    /// セッションがタスクに入った(リードなら lead)
    Joined {
        session: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lead: bool,
    },
    /// セッションがタスクから出た(立てられなかった、など)
    Left {
        session: String,
    },
    /// タスクが終わった
    Closed {
        reason: String,
    },
    /// 出す予定の PR を足した
    PrPlanned {
        n: u32,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replaces: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<bool>,
    },
    /// このあともチケットの PR が続くかを、言い直した
    PrMarked {
        n: u32,
        more: bool,
    },
    /// PR を積んだ先を変えた(無ければ外した)
    PrStacked {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<u32>,
    },
    /// まだ作っていない PR の、本文(と題)を書いた
    PrWritten {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        body: String,
    },
    /// 出す予定の PR に、GitHub の PR を結び付けた
    PrLinked {
        n: u32,
        url: String,
        state: PrState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// GitHub で見た PR の状態(開いている・マージ済み・閉じた)
    PrSeen {
        n: u32,
        state: PrState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// 出す予定の PR を、置き換えた・取りやめた
    PrSettled {
        n: u32,
        state: PrState,
    },
    /// PR を出さないタスクで、完了と決めた
    Done,
    /// 残った変更を捨ててよいと答えた(そのときの worktree の様子の印)
    Discarded {
        digest: String,
    },
    /// 決めた
    Decided {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<String>,
    },
    /// ワークフローの出来事
    Flow {
        flow: crate::flow::FlowEvent,
    },
    /// 片付けようとしたら、マージされていない変更が残っていた
    LeftFound {
        digest: String,
        items: Vec<String>,
    },
    /// 人が文で答えたものに、返事を添えて出し直した(見立てを持てない質問)
    Replied {
        ask: String,
        note: String,
    },
    /// 人が、選ばずに文で答えた(`Answered` と一緒に書く)
    Heard {
        ask: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// 残った変更を捨ててよいかを、見立てを添えて人に上げた
    LeftRaised {
        note: String,
    },
    /// 人が、ワークフローの質問への答えのほかで、マージに口を出した(やめた・ほかの質問に答えた・チケットを取りやめた、など)
    /// 前の版も許しを取り消せるように、どれも同じ出来事にする
    Spoke {
        words: String,
        #[serde(default)]
        by: SpokeBy,
    },
    /// レビューが、マージの前に人に聞いたほうがよいとした(使わなかった答えのものも)
    RaisedByReview {
        why: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    /// ブランチ `branch` を見たときに上がったわけは、PR `url` のもの
    RaisedOn {
        branch: String,
        url: String,
    },
    /// 人への質問 `ask` の、題と短い説明を書いた(前に書いたものがあれば、置き換える)
    Worded(Worded),
    /// 残った変更は残すと答えた
    LeftKept {
        digest: String,
    },
    /// 聞いた変更は、もう残っていない
    LeftGone,
    /// 聞いたことに答えた。続きの出来事を一緒に書く(片方だけが残らないように)
    Answered {
        answer: crate::ask::Answer,
        then: Vec<Event>,
    },
    /// 人が画面で答えたことを、リードか窓口に知らせた
    AnswerTold {
        ask: String,
        /// 答えの何番目か(前の版の記録には無い)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<usize>,
        told: crate::ask::AnswerTold,
    },
    /// 人が中断すると決めた
    Paused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        human: Option<String>,
    },
    /// 中断を解いた(続きから始めた)
    Unpaused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        human: Option<String>,
    },
    /// 人に聞く前に待つことを付けた
    Held {
        n: u32,
        why: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// 待つことが済んだ
    HoldDone {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
}

/// 質問に添える文(確かめた結果・見立て)の長さの上限(文字)
pub const MAX_LONG_NOTE: usize = 4000;

/// 質問に添える文 `what` を整える(空なら無し)
pub fn check_long_note(note: Option<String>, what: &str) -> Result<Option<String>> {
    let note = note.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if note.as_ref().is_some_and(|t| t.chars().count() > MAX_LONG_NOTE) {
        bail!("{what}は、{MAX_LONG_NOTE} 文字までにする(長いものは、ファイルに書いて場所を書く)");
    }
    Ok(note)
}

pub struct Tasks {
    dir: PathBuf,
    list: BTreeMap<String, TaskRec>,
    /// 記録を書いた数(画面に流す一覧を作り直すかを決めるため)
    writes: u64,
    /// ID を決めて、記録するまで押さえているもの
    reserved: BTreeSet<String>,
}

/// タスクの ID に使える形(`t-` に英小文字と数字)
pub fn valid_task_id(s: &str) -> bool {
    s.strip_prefix("t-").is_some_and(|r| {
        !r.is_empty() && r.len() <= 32 && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

impl Tasks {
    /// 記録をすべて読み直す
    pub fn load(data_dir: &Path) -> Result<Self> {
        let dir = data_dir.join("tasks");
        garenne_pty::create_private_dir(&dir)?;
        let mut list = BTreeMap::new();
        for entry in std::fs::read_dir(&dir).with_context(|| format!("{} を読めない", dir.display()))? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !valid_task_id(&id) || !entry.file_type()?.is_dir() {
                continue;
            }
            // 1つのタスクの記録が読めなくても、本体は立ち上げる(ほかのタスクやセッションまで使えなくならないように)
            match load_one(&id, &entry.path().join("events.jsonl")) {
                Ok(Some(rec)) => {
                    list.insert(id, rec);
                }
                Ok(None) => {}
                Err(e) => eprintln!("garenne: タスク {id} の記録を読めないので飛ばす: {e:#}"),
            }
        }
        Ok(Tasks { dir, list, writes: 0, reserved: BTreeSet::new() })
    }

    pub fn all(&self) -> impl Iterator<Item = &TaskRec> {
        self.list.values()
    }

    pub fn get(&self, id: &str) -> Option<&TaskRec> {
        self.list.get(id)
    }

    /// セッションが入っている(終わっていない)タスク。リードは、2つ持つことがある
    pub fn held(&self, session: &str) -> Vec<&TaskRec> {
        self.list.values().filter(|t| !t.closed && t.sessions.iter().any(|s| s == session)).collect()
    }

    /// セッションが入っていたタスクが、もう全部終わっているなら、その1つ(worktree は、ほかのタスクが使っていることがある)
    pub fn left_task(&self, session: &str) -> Option<&TaskRec> {
        let was = |t: &&TaskRec| t.closed && t.sessions.iter().any(|s| s == session);
        self.list.values().find(was).filter(|_| self.held(session).is_empty())
    }

    /// セッションがフォルダ `dir` でしている仕事のタスク([`Tasks::pick`])
    pub fn here(&self, session: &str, dir: Option<&Path>) -> Result<Option<&TaskRec>> {
        self.pick(session, self.held(session), dir)
    }

    /// `held`(`session` が入っている開いているタスク)のうち、フォルダ `dir` でしている仕事のもの。`dir` を worktree に含む
    /// ものがあれば、それ。無ければ、1つだけならそれにし、2つ以上なら断る(別のタスクに、報告や答えを結び付けないように)。
    /// もう片付けた自分のタスクの worktree からも断る(残っているほうのことだとは言えない)
    pub fn pick<'a>(
        &'a self,
        session: &str,
        held: Vec<&'a TaskRec>,
        dir: Option<&Path>,
    ) -> Result<Option<&'a TaskRec>> {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let dir = dir.map(real);
        let inside = |t: &TaskRec| dir.as_ref().is_some_and(|d| d.starts_with(real(Path::new(&t.worktree))));
        if let Some(t) = held.iter().find(|t| inside(t)) {
            return Ok(Some(t));
        }
        let over = |t: &&TaskRec| t.closed && t.sessions.iter().any(|s| s == session) && inside(t);
        let why = match (held.as_slice(), self.list.values().find(over)) {
            ([], _) => return Ok(None),
            (_, Some(t)) => format!("いるフォルダは、もう終わったタスク {}「{}」のもの", t.id, t.title),
            ([one], None) => return Ok(Some(one)),
            _ => format!("タスクを {} つ持っている", held.len()),
        };
        let all: Vec<_> = held.iter().map(|t| format!("{}「{}」({})", t.id, t.title, t.worktree)).collect();
        bail!(
            "{why}ので、どれのことか決められない。そのタスクの worktree で頼む(受けるコマンドなら、--task か ID、--ticket で指してもよい): {}",
            all.join("、")
        )
    }

    /// リードに、もう1つのタスクを持たせる
    pub fn take(&mut self, id: &str, lead: &str) -> Result<TaskRec> {
        let held = self.held(lead);
        if held.len() >= MAX_HELD {
            bail!("{lead} は、もうタスクを {} つ持っている", held.len());
        }
        if held.is_empty() || held.iter().any(|t| t.lead.as_deref() != Some(lead)) {
            bail!("{lead} は、開いているタスクのタスクリードでない");
        }
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if t.closed {
            bail!("タスク {id} はもう終わっている");
        }
        if let Some(other) = &t.lead {
            bail!("タスク {id} には、もうタスクリード {other} がいる");
        }
        self.record(id, Event::Joined { session: lead.to_string(), lead: true })
    }

    /// `groups`(同じ会話を続けたセッションの組)のうち、入っている仕事が全部閉じているもの(どの仕事にも入っていないものは含まない)
    pub fn finished(&self, groups: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
        let of = |ids: &BTreeSet<String>, closed: bool| {
            self.all().any(|t| t.closed == closed && t.sessions.iter().any(|s| ids.contains(s)))
        };
        groups.iter().filter(|(_, ids)| of(ids, true) && !of(ids, false)).map(|(id, _)| id.clone()).collect()
    }

    /// どれかのタスクに入っている(入っていた)セッションの ID(新しいセッションに、同じ ID を使い回さないように)
    pub fn members(&self) -> BTreeSet<String> {
        self.list.values().flat_map(|t| t.sessions.iter().cloned()).collect()
    }

    /// 終わっていないタスクが使っている枠
    pub fn used_worktrees(&self) -> BTreeSet<PathBuf> {
        self.list.values().filter(|t| !t.closed).map(|t| PathBuf::from(&t.worktree)).collect()
    }

    /// 新しい ID を決めて押さえる(作るか、`release` で放すまで)
    pub fn mint_id(&mut self) -> Result<String> {
        for _ in 0..100 {
            let id = format!("t-{}", crate::session::random_base36(6)?);
            if !self.list.contains_key(&id) && !self.reserved.contains(&id) && !self.dir.join(&id).exists() {
                self.reserved.insert(id.clone());
                return Ok(id);
            }
        }
        bail!("タスクの ID を決められない")
    }

    pub fn release(&mut self, id: &str) {
        self.reserved.remove(id);
    }

    pub fn create(&mut self, id: &str, c: Created) -> Result<TaskRec> {
        if !self.reserved.contains(id) {
            bail!("押さえていないタスクの ID: {id}");
        }
        let dir = self.dir.join(id);
        garenne_pty::create_private_dir(&dir)?;
        let at_ms = crate::store::now_ms();
        self.write(id, at_ms, &Event::Created(c.clone()))?;
        self.reserved.remove(id);
        let rec = from_created(id, at_ms, c);
        self.list.insert(id.to_string(), rec.clone());
        Ok(rec)
    }

    /// セッションをタスクに入れる
    pub fn join(&mut self, id: &str, session: &str, lead: bool) -> Result<TaskRec> {
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if t.closed {
            bail!("タスク {id} はもう終わっている");
        }
        if let Some(other) = self.held(session).into_iter().find(|o| o.id != id) {
            bail!("{session} はもうタスク {} に入っている", other.id);
        }
        // 中断するときに止めたものを見たあとで、増えないように
        if t.paused.is_some() && !lead {
            bail!("タスク {id} は中断しているので、エージェントを始めない");
        }
        self.record(id, Event::Joined { session: session.to_string(), lead })
    }

    /// 開いているタスクの、前のタスクリードか(宛てた通知は、いまのタスクリードに移る)
    pub fn was_lead(&self, session: &str) -> bool {
        self.list.values().any(|t| !t.closed && t.past_leads.iter().any(|s| s == session))
    }

    /// タスクリード `old` の開いているタスクを、`new` に持たせられるか(別の開いているタスクに入っているものには、持たせない)
    pub fn can_hand_over(&self, old: &str, new: &str) -> bool {
        // 2つのうち1つだけを替えたところで止まり、会話がさらに移っていても、同じタスクリードが持っていたものと分かるように、
        // 前のタスクリードも見る
        let led = self.held(old).into_iter().filter(|t| t.lead.as_deref() == Some(old));
        let kin: BTreeSet<&String> = led.flat_map(|t| &t.sessions).collect();
        !kin.is_empty() && self.held(new).iter().all(|t| t.sessions.iter().any(|s| kin.contains(s)))
    }

    /// タスクリード `old` の開いているタスクを、全部 `new` に持たせる
    pub fn hand_over(&mut self, old: &str, new: &str) -> Result<Vec<TaskRec>> {
        if !self.can_hand_over(old, new) {
            return Ok(Vec::new());
        }
        let led = self.held(old).into_iter().filter(|t| t.lead.as_deref() == Some(old));
        let ids: Vec<String> = led.map(|t| t.id.clone()).collect();
        ids.iter().map(|id| self.record(id, Event::Joined { session: new.to_string(), lead: true })).collect()
    }

    /// セッションをタスクから出す(入れたあとに立てられなかったとき)
    pub fn leave(&mut self, id: &str, session: &str) -> Result<TaskRec> {
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if !t.sessions.iter().any(|s| s == session) {
            return Ok(t.clone());
        }
        self.record(id, Event::Left { session: session.to_string() })
    }

    pub fn close(&mut self, id: &str, reason: &str) -> Result<TaskRec> {
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if t.closed {
            return Ok(t.clone());
        }
        self.record(id, Event::Closed { reason: reason.to_string() })
    }

    /// 中断したことを残す(もう中断していれば、初めの記録のまま)。タスクリードは止めない
    pub fn pause(
        &mut self,
        id: &str,
        by: Option<String>,
        reason: Option<String>,
        human: Option<String>,
    ) -> Result<TaskRec> {
        let t = self.open(id)?;
        if t.paused.is_some() {
            return Ok(t.clone());
        }
        self.record(id, Event::Paused { by, reason, human })
    }

    /// 中断を解いたことを残す(中断していなければ、何もしない)
    pub fn unpause(&mut self, id: &str, by: Option<String>, human: Option<String>) -> Result<TaskRec> {
        let t = self.open(id)?;
        if t.paused.is_none() {
            return Ok(t.clone());
        }
        self.record(id, Event::Unpaused { by, human })
    }

    /// 開いているタスク(終わっていれば断る)
    fn open(&self, id: &str) -> Result<&TaskRec> {
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if t.closed {
            bail!("タスク {id} はもう終わっている");
        }
        Ok(t)
    }

    fn pr(&self, id: &str, n: u32) -> Result<&PlannedPr> {
        self.open(id)?.prs.iter().find(|p| p.n == n).with_context(|| format!("タスク {id} に PR {n} の予定が無い"))
    }

    /// 書いてから、メモリの姿に当てる
    fn record(&mut self, id: &str, ev: Event) -> Result<TaskRec> {
        let at_ms = crate::store::now_ms();
        self.write(id, at_ms, &ev)?;
        let t = self.list.get_mut(id).unwrap();
        apply(t, at_ms, ev);
        self.writes += 1;
        Ok(t.clone())
    }

    /// 読み直してから、作ったあとの出来事を記録に書いた数
    pub fn writes(&self) -> u64 {
        self.writes
    }

    /// 出す予定の PR を足す
    pub fn plan(&mut self, id: &str, title: &str, ticket: Option<String>, on: Option<u32>) -> Result<TaskRec> {
        self.plan_for(id, title, on, For { ticket, ..Default::default() })
    }

    /// 出す予定の PR を、どのチケットのものかと、最後かを添えて足す
    pub fn plan_for(&mut self, id: &str, title: &str, on: Option<u32>, of: For) -> Result<TaskRec> {
        let t = self.open(id)?;
        if t.done {
            bail!("タスク {id} は PR を出さずに完了と決めてある");
        }
        check_lower(t, on)?;
        let n = t.prs.iter().map(|p| p.n).max().unwrap_or(0) + 1;
        let For { ticket, also, more } = of;
        self.record(id, Event::PrPlanned { n, title: title.to_string(), replaces: None, on, ticket, also, more })
    }

    /// PR `n` のあとも、チケットの PR が続くかを言い直す
    pub fn mark(&mut self, id: &str, n: u32, more: bool) -> Result<TaskRec> {
        if self.pr(id, n)?.more == Some(more) {
            return Ok(self.list[id].clone());
        }
        self.record(id, Event::PrMarked { n, more })
    }

    /// PR `n` を積んだ先を `on` にする(無ければ外す)
    pub fn stack(&mut self, id: &str, n: u32, on: Option<u32>) -> Result<TaskRec> {
        self.pr(id, n)?;
        let t = self.open(id)?;
        check_lower(t, on)?;
        // 積んだ先をたどって、自分に戻らないように
        let p = t.prs.iter().find(|p| p.n == n).context("PR が無い")?;
        let next = PlannedPr { on, ..p.clone() };
        if on == Some(n) || t.lowers(&next).iter().any(|q| q.n == n) {
            bail!("PR {n} を、自分の上には積めない");
        }
        self.record(id, Event::PrStacked { n, on })
    }

    /// まだ作っていない PR の、本文(と題)を書く
    pub fn write_pr(&mut self, id: &str, n: u32, title: Option<String>, body: String) -> Result<TaskRec> {
        if self.pr(id, n)?.state != PrState::NotCreated {
            bail!("PR {n} は、もう作ってある。本文は GitHub で直す");
        }
        // GitHub の本文の上限
        if body.trim().is_empty() || body.chars().count() > 65_536 {
            bail!("PR の本文は、空でない 65536 文字までにする");
        }
        self.record(id, Event::PrWritten { n, title, body })
    }

    /// 出す予定の PR に、作った GitHub の PR を結び付ける
    pub fn link(&mut self, id: &str, n: u32, url: &str, state: PrState, head: Option<String>) -> Result<TaskRec> {
        let p = self.pr(id, n)?;
        if p.state != PrState::NotCreated {
            bail!("PR {n} の予定には、もう PR が結び付いている({})", p.url.as_deref().unwrap_or("-"));
        }
        if !matches!(state, PrState::Open | PrState::Merged | PrState::Closed) {
            bail!("GitHub の PR の状態でない: {state:?}");
        }
        if let Some(o) = self
            .list
            .values()
            .flat_map(|t| t.prs.iter().map(move |p| (t, p)))
            .find(|(t, p)| p.url.as_deref() == Some(url) && !(t.id == id && p.n == n) && !t.closed)
        {
            bail!("{url} は、もうタスク {} の PR {} に結び付いている", o.0.id, o.1.n);
        }
        self.record(id, Event::PrLinked { n, url: url.to_string(), state, head })
    }

    /// GitHub で見た状態を入れる(結び付いていて、開いているか閉じたものだけ。変わっていなければ書かない)
    pub fn seen(&mut self, id: &str, n: u32, state: PrState, head: Option<String>) -> Result<TaskRec> {
        let p = self.pr(id, n)?;
        if !matches!(state, PrState::Open | PrState::Merged | PrState::Closed) {
            bail!("GitHub の PR の状態でない: {state:?}");
        }
        if !matches!(p.state, PrState::Open | PrState::Closed)
            || (p.state == state && (head.is_none() || p.head == head))
        {
            return Ok(self.list[id].clone());
        }
        self.record(id, Event::PrSeen { n, state, head })
    }

    /// マージされずに閉じた PR に答える:置き換える(置き換え先を出す予定に足す)か、取りやめる
    pub fn answer(&mut self, id: &str, n: u32, replace_with: Option<&str>, who: Answering) -> Result<TaskRec> {
        let p = self.pr(id, n)?;
        if p.state != PrState::Closed {
            bail!("PR {n} はマージされずに閉じたものでない(今は {:?})。答えるのは閉じた PR だけ", p.state);
        }
        let ask = crate::ask::pr_id(id, n);
        match replace_with {
            Some(title) => {
                let next = self.open(id)?.prs.iter().map(|p| p.n).max().unwrap_or(0) + 1;
                // 置き換えた先も、同じチケットのもの
                let (ticket, also, more, on) = (p.ticket.clone(), p.also.clone(), p.more, p.on);
                let then = vec![
                    Event::PrPlanned { n: next, title: title.to_string(), replaces: Some(n), on, ticket, also, more },
                    Event::PrSettled { n, state: PrState::Superseded },
                ];
                self.settle(id, who, &ask, "replace", Some(title.into()), then)
            }
            None => {
                let then = vec![Event::PrSettled { n, state: PrState::Cancelled }];
                self.settle(id, who, &ask, "cancel", None, then)
            }
        }
    }

    /// 今聞いていること `ask` に、`choice` で答える。答えと続きの出来事を、1行で一緒に書く
    fn settle(
        &mut self,
        id: &str,
        who: Answering,
        ask: &str,
        choice: &str,
        text: Option<String>,
        then: Vec<Event>,
    ) -> Result<TaskRec> {
        if let Some(want) = who.ask.as_deref().filter(|w| *w != ask) {
            bail!("{want} は、もう聞いていない(今は {ask})。`garenne asks` で見て、答え直す");
        }
        let now = self.open(id)?.asks().into_iter().find(|a| a.id == ask);
        let now = now.with_context(|| format!("{ask} は、もう聞いていない"))?;
        if now.direct && choice == crate::ask::ALLOW && !who.screen && who.by.is_some() {
            bail!(
                "これは、人が自分で答える(garenne の画面か、人のターミナルから)。人の言葉を伝えて答えることはできない"
            );
        }
        let by_hand = (now.direct || now.desk) && who.by.is_none();
        let again = who.fixed && choice == "retry";
        // 人がターミナルで文を書いたなら、それが人の言葉
        let by_hand = by_hand || (choice == crate::ask::OTHER && who.by.is_none());
        if now.needs_human(choice) && !again && !who.screen && !by_hand && who.said.is_none() {
            bail!("{}", crate::ask::human_decides(ask, choice));
        }
        let c = now.choices.iter().find(|c| c.key == choice).with_context(|| format!("選べない: {choice}"))?;
        let answer = crate::ask::Answer {
            ask: now.id.clone(),
            question: now.question.clone(),
            choice: c.key.clone(),
            label: c.label.clone(),
            text,
            by: who.by,
            screen: who.screen,
            note: who.note,
            said: who.said,
            told: None,
        };
        self.record(id, Event::Answered { answer, then })
    }

    /// 人が画面で答えたことを、リードか窓口に知らせた(もう終わったタスクでも書く)
    /// `n` は、答えの何番目か(0 から。同じ質問に2度答えることがある)
    pub fn answer_told(&mut self, id: &str, n: usize, told: crate::ask::AnswerTold) -> Result<TaskRec> {
        let ask = self.get(id).and_then(|t| t.answers.get(n)).map(|a| a.ask.clone()).context("答えが無い")?;
        self.record(id, Event::AnswerTold { ask, n: Some(n), told })
    }

    /// ワークフローが止まって聞いているか
    pub fn asking(&self, id: &str) -> bool {
        let status = self.get(id).and_then(|t| t.flow.as_ref()).map(|f| &f.status);
        matches!(status, Some(crate::flow::FlowStatus::Asking { .. }))
    }

    /// 人が、動いているワークフローをやめた
    pub fn stop_by_human(&mut self, id: &str) -> Result<TaskRec> {
        self.record(id, Event::Spoke { words: "人が「ワークフローをやめる」と答えた".into(), by: SpokeBy::Human })
    }

    #[cfg(test)]
    pub fn record_words(&mut self, id: &str, words: &str) {
        self.record(id, Event::Spoke { words: words.into(), by: SpokeBy::Human }).unwrap();
    }

    /// 仕事 `id` を離れたチケットの、いまの様子を、マージの質問に出す(前にもらった許しは、取り消す)
    pub fn show_tickets(&mut self, id: &str, now: &str) -> Result<()> {
        self.record(id, Event::Spoke { words: now.into(), by: SpokeBy::Tickets }).map(drop)
    }

    /// レビューが、人に聞いたほうがよいとしたわけを積む
    pub fn raise_from_review(&mut self, id: &str, why: Vec<String>, branch: Option<String>) -> Result<()> {
        if why.is_empty() {
            return Ok(());
        }
        self.record(id, Event::RaisedByReview { why, branch }).map(drop)
    }

    /// ブランチ `branch` で上がったわけを、その PR に結び付ける(その PR がマージされたら消せるように)
    pub fn raised_on(&mut self, id: &str, branch: &str, url: &str) -> Result<()> {
        let new = |c: &Concern| c.branch.as_deref() == Some(branch) && c.pr.as_deref() != Some(url);
        if !self.get(id).is_some_and(|t| t.raised.iter().any(new)) {
            return Ok(());
        }
        self.record(id, Event::RaisedOn { branch: branch.into(), url: url.into() }).map(drop)
    }

    /// 前にもらったマージの許しを、取り消す(`why` は、取り消したわけ)。`hit` のタスクのうち、進めていて、許しが残っているものだけ
    pub fn take_back(&mut self, why: &str, hit: impl Fn(&TaskRec) -> bool) -> Result<()> {
        use crate::flow::Consent;
        // もう済んだものに書くと、次の PR の質問に、起きていないことが出る
        let allowed = |t: &TaskRec| {
            let f = t.flow.as_ref().filter(|f| !t.closed && f.active());
            f.is_some_and(|f| f.consents.iter().any(|(c, _)| *c == Consent::Merge))
        };
        let ids: Vec<String> = self.all().filter(|t| allowed(t) && hit(t)).map(|t| t.id.clone()).collect();
        for id in ids {
            self.record(&id, Event::Spoke { words: why.into(), by: SpokeBy::Recall })?;
        }
        Ok(())
    }

    /// 止まって聞いているワークフローに答える
    pub fn answer_flow(
        &mut self,
        id: &str,
        who: Answering,
        choice: &str,
        flow: crate::flow::FlowEvent,
    ) -> Result<TaskRec> {
        let asked = self.open(id)?.flow.as_ref().map_or(0, |f| f.asked);
        self.settle(id, who, &crate::ask::flow_id(id, asked), choice, None, vec![Event::Flow { flow }])
    }

    /// 片付けようとしたら、マージされていない変更が残っていた。`again` なら、残すと答えたものも聞き直す(見張りの
    /// 片付けでは聞き直さず、人やリードが片付けを頼んだときだけ聞き直す)
    pub fn found_left(
        &mut self,
        id: &str,
        digest: &str,
        items: Vec<String>,
        again: bool,
        now_ms: u64,
    ) -> Result<TaskRec> {
        let t = self.open(id)?;
        if t.left.as_ref().is_some_and(|l| l.digest == digest && !(l.keep && again)) {
            return Ok(t.clone());
        }
        let churning = |l: &Left| l.items == items && l.same > 0 && now_ms < l.at_ms + LEFT_AGAIN_MS;
        // 捨ててよいと答えたあとに変わったものは、間を空けずに聞き直す(答えたのに、片付かないまま黙らないように)
        let answered = t.left.as_ref().is_some_and(|l| t.discarded.as_deref() == Some(&l.digest));
        if !again && !answered && t.left.as_ref().is_some_and(churning) {
            return Ok(t.clone());
        }
        self.record(id, Event::LeftFound { digest: digest.to_string(), items })
    }

    /// 聞いた変更は、もう残っていない
    pub fn left_gone(&mut self, id: &str) -> Result<TaskRec> {
        let t = self.open(id)?;
        if t.left.is_none() {
            return Ok(t.clone());
        }
        self.record(id, Event::LeftGone)
    }

    /// 人への質問 `w.ask` の文を書く。聞いていないものと、内輪の言葉の入ったものは断る
    pub fn word(&mut self, id: &str, w: Worded, tickets: &[String], unchecked: Option<String>) -> Result<TaskRec> {
        let t = self.open(id)?;
        if !t.asks().iter().any(|a| a.id == w.ask) {
            bail!("{} は、もう聞いていない(`garenne asks` で見る)", w.ask);
        }
        let mut w = Worded { ask: w.ask, question: w.question.trim().into(), body: w.body.trim().into() };
        w.check(t, tickets)?;
        if let Some(why) = unchecked {
            w.body = format!("{why}\n\n{}", w.body);
        }
        self.record(id, Event::Worded(w))
    }

    /// 聞いていること `ask` に、人が選ばずに文で答えた。続きの出来事は「聞いた」だけで、何も許さず、何も進めない
    pub fn words(&mut self, id: &str, ask: &str, text: &str, head: Option<String>, who: Answering) -> Result<TaskRec> {
        let text = crate::question::one_line(text, "答えの文")?;
        let words = who.said.clone().unwrap_or(text.clone());
        let then = vec![Event::Heard { ask: ask.into(), text: words, head }];
        self.settle(id, who, ask, crate::ask::OTHER, Some(text), then)
    }

    /// 人が文で答えた `ask` に返事を添えて、人に出し直す
    pub fn reply(&mut self, id: &str, ask: &str, note: Option<String>) -> Result<TaskRec> {
        let note = check_long_note(note, "返事")?.context("返事を書く")?;
        if self.open(id)?.heard_on(ask).is_none() {
            bail!("{ask} は、人が文で答えて返事を待っているものでない");
        }
        self.record(id, Event::Replied { ask: ask.into(), note })
    }

    /// 残った変更を捨ててよいか(聞いていること `ask`)を、見立てを添えて人に上げる
    pub fn raise_left(&mut self, id: &str, ask: &str, note: Option<String>) -> Result<TaskRec> {
        let note = check_long_note(note, "見立て")?.context("人が決められるように、何が消えるかと見立てを書く")?;
        let t = self.open(id)?;
        let now =
            t.left.as_ref().map(|l| crate::ask::left_id(id, l.asked)).filter(|a| t.asks().iter().any(|x| x.id == *a));
        match now {
            Some(now) if now == ask => self.record(id, Event::LeftRaised { note }),
            Some(now) => bail!("{ask} は、もう聞いていない(今は {now})。中身を見直してから、上げ直す"),
            None => bail!("{ask} は、もう聞いていない"),
        }
    }

    /// 残った変更を残すと答える。前に捨ててよいと答えたものを、片付く前に取り消すのにも使う
    pub fn keep(&mut self, id: &str, who: Answering) -> Result<TaskRec> {
        let t = self.open(id)?;
        let digest = t.left.as_ref().map(|l| l.digest.clone()).or(t.discarded.clone());
        let digest = digest.with_context(|| format!("タスク {id} の残った変更は聞いていない"))?;
        let ask = t.left.as_ref().map(|l| crate::ask::left_id(id, l.asked));
        let then = Event::LeftKept { digest };
        match ask.filter(|a| who.ask.is_some() || t.asks().iter().any(|x| x.id == *a)) {
            Some(ask) => self.settle(id, who, &ask, "keep", None, vec![then]),
            None => self.record(id, then),
        }
    }

    /// 人に聞く前に待つことを付ける(まだ聞いていない段のものにも効く)
    pub fn hold(&mut self, id: &str, why: &str, by: Option<String>) -> Result<TaskRec> {
        let n = self.open(id)?.holds.len() as u32 + 1;
        let why = crate::ask::check_note(Some(why.into()))?.context("待つわけを書く")?;
        self.record(id, Event::Held { n, why, by })
    }

    /// 待つことが済んだ
    pub fn hold_done(
        &mut self,
        id: &str,
        n: u32,
        note: Option<String>,
        head: Option<String>,
        by: Option<String>,
    ) -> Result<TaskRec> {
        let h = self.open(id)?.holds.iter().find(|h| h.n == n);
        let h = h.with_context(|| format!("タスク {id} に、待つこと {n} は無い"))?;
        if h.done.is_some() {
            bail!("待つこと {n}「{}」は、もう済んでいる", h.why);
        }
        let note = check_long_note(note, "確かめた結果")?;
        self.record(id, Event::HoldDone { n, head, note, by })
    }

    /// まだ作っていない PR の予定を取りやめる
    pub fn drop_plan(&mut self, id: &str, n: u32) -> Result<TaskRec> {
        let p = self.pr(id, n)?;
        if p.state != PrState::NotCreated {
            bail!("PR {n} はもう作ってある。取りやめるのは、まだ作っていない予定だけ(閉じた PR は `task pr answer`)");
        }
        self.record(id, Event::PrSettled { n, state: PrState::Cancelled })
    }

    /// PR を出さないタスクを、完了と決める
    pub fn done(&mut self, id: &str) -> Result<TaskRec> {
        if !self.open(id)?.prs.is_empty() {
            bail!("タスク {id} には出す予定の PR がある。片付けは PR の状態で決まる");
        }
        self.record(id, Event::Done)
    }

    /// 残った変更を捨ててよいと答える。人が、聞かれた様子のものについて答えたときだけ(聞く前には決められない)
    pub fn discard(&mut self, id: &str, digest: &str, who: Answering) -> Result<TaskRec> {
        let then = Event::Discarded { digest: digest.to_string() };
        let t = self.open(id)?;
        let left = t.left.as_ref().filter(|l| l.digest == digest).map(|l| crate::ask::left_id(id, l.asked));
        match left.filter(|a| t.asks().iter().any(|x| x.id == *a)) {
            Some(ask) => self.settle(id, who, &ask, crate::ask::DISCARD, None, vec![then]),
            None => bail!("残った変更が、聞いたときから変わった。`garenne asks` で見て、答え直す"),
        }
    }

    /// ワークフローの出来事を書く。`decide` は今の様子を見て、書くものを決める(None なら書かない)。見ることと書くことを
    /// 1つの鍵の中でするので、あいだに様子が変わらない
    pub fn flow(
        &mut self,
        id: &str,
        decide: impl FnOnce(&TaskRec) -> Result<Option<crate::flow::FlowEvent>>,
    ) -> Result<TaskRec> {
        let t = self.open(id)?;
        match decide(t)? {
            Some(flow) => self.record(id, Event::Flow { flow }),
            None => Ok(t.clone()),
        }
    }

    /// 決定を記録する(タスクの記録が正。プロジェクトの索引にも足す。索引に足せなくても、本体が立ち上がるときに
    /// 足し直すので、決定は記録したとする)
    pub fn decide(
        &mut self,
        id: &str,
        title: &str,
        body: Option<String>,
        by: &str,
        role: Option<String>,
        scope: Option<String>,
    ) -> Result<Decision> {
        self.open(id)?;
        let did = self.mint_decision_id()?;
        let t = self.record(
            id,
            Event::Decided { id: did.clone(), title: title.to_string(), body, by: by.to_string(), role, scope },
        )?;
        let d = t.decisions.iter().find(|d| d.id == did).cloned().context("記録した決定が無い")?;
        if let Err(e) = self.index_one(&t, &d) {
            eprintln!("garenne: 決定 {did} を、プロジェクトの索引に足せない(本体が立ち上がるときに足し直す): {e:#}");
        }
        Ok(d)
    }

    /// すべての決定(タスクの ID とプロジェクトの名前を添えて、決めた順)
    pub fn decisions(&self) -> Vec<IndexedDecision> {
        let mut v: Vec<IndexedDecision> = self
            .list
            .values()
            .flat_map(|t| {
                let project = project_of(t);
                t.decisions.iter().map(move |d| IndexedDecision {
                    v: LINE_VERSION,
                    task: t.id.clone(),
                    project: project.clone(),
                    decision: d.clone(),
                })
            })
            .collect();
        // 時刻だけで並べる(同じミリ秒のものは、タスクの中で記録した順のまま)
        v.sort_by_key(|d| d.decision.at_ms);
        v
    }

    fn mint_decision_id(&self) -> Result<String> {
        let taken: BTreeSet<&str> =
            self.list.values().flat_map(|t| t.decisions.iter().map(|d| d.id.as_str())).collect();
        for _ in 0..100 {
            let id = format!("d-{}", crate::session::random_base36(6)?);
            if !taken.contains(id.as_str()) {
                return Ok(id);
            }
        }
        bail!("決定の ID を決められない")
    }

    fn index_path(&self, project: &str) -> PathBuf {
        self.dir.parent().unwrap_or(&self.dir).join("projects").join(project).join("decisions.jsonl")
    }

    fn index_one(&self, t: &TaskRec, d: &Decision) -> Result<()> {
        let project = project_of(t);
        let path = self.index_path(&project);
        garenne_pty::create_private_dir(path.parent().context("索引の置き場が無い")?)?;
        append_json(&path, &IndexedDecision { v: LINE_VERSION, task: t.id.clone(), project, decision: d.clone() })
    }

    /// プロジェクトの索引を、タスクの記録と決定の ID で突き合わせて、足りない行を足す(本体が立ち上がるときに)
    pub fn sync_index(&self) {
        let mut by_project: BTreeMap<String, Vec<IndexedDecision>> = BTreeMap::new();
        for d in self.decisions() {
            by_project.entry(d.project.clone()).or_default().push(d);
        }
        for (project, list) in by_project {
            let path = self.index_path(&project);
            let have: BTreeSet<String> = match read_repaired(&path) {
                Ok(Some(buf)) => buf
                    .split(|&c| c == b'\n')
                    .filter_map(|l| serde_json::from_slice::<serde_json::Value>(l).ok())
                    .filter_map(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
                    .collect(),
                Ok(None) => BTreeSet::new(),
                Err(e) => {
                    eprintln!("garenne: プロジェクト {project} の決定の索引を読めない: {e:#}");
                    continue;
                }
            };
            for d in list.into_iter().filter(|d| !have.contains(&d.decision.id)) {
                let t = &self.list[&d.task];
                if let Err(e) = self.index_one(t, &d.decision) {
                    eprintln!("garenne: 決定 {} を、プロジェクトの索引に足せない: {e:#}", d.decision.id);
                }
            }
        }
    }

    fn write(&self, id: &str, at_ms: u64, ev: &Event) -> Result<()> {
        append_json(&self.dir.join(id).join("events.jsonl"), &Line { v: LINE_VERSION, at_ms, ev })
    }
}

/// レビューが、マージの前に人に聞いたほうがよいとしたこと
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Concern {
    pub why: String,
    /// 見たブランチ(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// そのブランチの PR(関門で分かる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
}

impl TaskRec {
    /// `told` に知らせたことは、`to` にも届くか。同じセッションか、`told` が前のタスクリードで、通知が `to` に移るもの
    pub fn reaches(&self, told: &str, to: &str) -> bool {
        told == to || self.lead.as_deref() == Some(to) && self.past_leads.iter().any(|s| s == told)
    }

    /// 進めてよいか(終わっても、中断してもいない)
    pub fn goes_on(&self) -> bool {
        !self.closed && self.paused.is_none()
    }

    /// マージの前に、人に聞いたほうがよいとされたわけ。いまの PR のものと言い切れないものも、見たブランチを添えて出す(絞ると、隠れる道が
    /// できる)
    pub fn raised_now(&self) -> Vec<String> {
        let pr = self.flow.as_ref().and_then(|f| f.pr.as_ref());
        let show = |c: &Concern| match &c.branch {
            Some(b) if c.pr.is_none() || c.pr.as_ref() != pr => {
                format!("{}(ブランチ {} を見たとき)", c.why, crate::visible_line(b))
            }
            _ => c.why.clone(),
        };
        self.raised.iter().map(show).collect()
    }

    /// PR `p` の、予定の中の順。置き換えた先は、元の予定のところに入る
    pub fn place(&self, p: &PlannedPr) -> u32 {
        let mut p = p;
        // 記録がおかしくても回り続けないように、数で切る
        for _ in 0..self.prs.len() {
            let Some(q) = p.replaces.and_then(|n| self.prs.iter().find(|q| q.n == n)) else { break };
            p = q;
        }
        p.n
    }

    /// 進めたワークフロー(古いものから)
    pub fn flows(&self) -> impl DoubleEndedIterator<Item = &crate::flow::Flow> {
        self.past_flows.iter().map(|f| &**f).chain(&self.flow)
    }

    /// いまのワークフローで進めている PR の予定。出したものは、その URL で見る(置き換えたら、置き換えた先)。始め直したばかり
    /// で、やめた前の流れの PR がまだ残っていれば、その続きか次の PR かが分からないので、無しとする
    pub fn this_pr(&self) -> Option<&PlannedPr> {
        let f = self.flow.as_ref()?;
        let of = |url: &String| {
            let mut p = self.prs.iter().find(|p| p.url.as_ref() == Some(url))?;
            // 記録がおかしくても回り続けないように、数で切る
            for _ in 0..self.prs.len() {
                let Some(next) = self.prs.iter().find(|q| q.replaces == Some(p.n)) else { break };
                p = next;
            }
            Some(p).filter(|p| !matches!(p.state, PrState::Cancelled | PrState::Superseded))
        };
        if let Some(p) = f.pr.as_ref().and_then(of) {
            return Some(p);
        }
        // PR の段に着く前にやめた流れは、飛ばす
        let mut old = self.past_flows.iter().rev().filter(|p| p.ticket == f.ticket);
        let last = old.find(|p| p.pr.is_some() || p.status != crate::flow::FlowStatus::Stopped);
        let left =
            last.filter(|l| l.status == crate::flow::FlowStatus::Stopped).and_then(|l| l.pr.as_ref()).and_then(of);
        match left.is_some_and(|p| p.state != PrState::Merged) {
            true => None,
            false => self.next_pr(),
        }
    }

    /// ワークフローが次に出す PR の予定。どのチケットのものかが分かっていれば、ほかのチケットの予定は選ばない
    pub fn next_pr(&self) -> Option<&PlannedPr> {
        let of = self.flow.as_ref().and_then(|f| f.ticket.as_ref());
        let left = || self.prs.iter().filter(|p| p.state == PrState::NotCreated);
        left()
            .find(|p| of.is_some_and(|of| p.is_for(of)))
            .or_else(|| left().find(|p| of.is_none() || p.ticket.is_none()))
    }

    /// `p` を積んだ、下の PR(すぐ下から順に)。置き換えたものは置き換えた先を見る。取りやめたものは、
    /// PR を作っていなければ飛ばす(作ってあれば、その変更が上のブランチに残っているかもしれないので、入れる)
    pub fn lowers(&self, p: &PlannedPr) -> Vec<&PlannedPr> {
        let (mut out, mut at) = (Vec::new(), p.on);
        // 記録がおかしくても回り続けないように、数で切る
        for _ in 0..2 * self.prs.len() {
            let Some(q) = at.and_then(|n| self.prs.iter().find(|q| q.n == n)) else { break };
            let next = self.prs.iter().find(|r| r.replaces == Some(q.n)).map(|r| r.n);
            at = match q.state {
                PrState::Superseded => next.or(q.on),
                PrState::Cancelled if q.url.is_none() => q.on,
                _ => {
                    out.push(q);
                    q.on
                }
            };
        }
        out
    }

    /// PR `p` を、まだ既定ブランチに出したりマージしたりできないわけ:積んだ下が、全部はマージされていない(下の変更まで一緒に
    /// 入ってしまう)
    pub fn stack_blocker(&self, p: &PlannedPr) -> Option<String> {
        let lowers = self.lowers(p);
        let q = lowers.iter().find(|q| q.state != PrState::Merged)?;
        let (n, title, id) = (p.n, &p.title, &self.id);
        if q.state != PrState::Cancelled {
            return Some(format!(
                "PR {n}「{title}」は PR {}「{}」の上に積んであり、下がまだマージされていない。下がマージされてから(`garenne task refresh {id}` で見直せる)やり直す",
                q.n, q.title
            ));
        }
        // 取りやめたものの下に、まだ残っているものがあれば、外さずにそちらへ付け直す
        let rest = lowers.iter().find(|r| !matches!(r.state, PrState::Merged | PrState::Cancelled));
        let to = rest.map_or("--none".into(), |r| format!("--on {}", r.n));
        Some(format!(
            "PR {n}「{title}」を積んだ PR {}「{}」は、マージせずに取りやめた。その変更がこのブランチに残っていないのを確かめ、`garenne task pr stack {n} {to} --task {id}` で積んだ先を直してからやり直す",
            q.n, q.title
        ))
    }

    /// まだ片付けられない理由(残った変更は別に確かめる)。空なら片付けてよい
    pub fn blockers(&self) -> Vec<String> {
        self.flow_blocker().into_iter().chain(self.pr_blockers()).collect()
    }

    /// 進めているワークフロー。この枠とリードを使う(待っている・聞いているあいだも)
    pub fn flow_blocker(&self) -> Option<String> {
        let f = self.flow.as_ref().filter(|f| f.active())?;
        let stop = match self.human_flow() {
            true => "どうするかは人が決める。`garenne asks` で見る".to_string(),
            false => format!("やめるなら `garenne task flow stop --task {}`", self.id),
        };
        Some(format!("ワークフロー {} を進めている(段 {}。{stop})", f.name, f.at))
    }

    /// ワークフローが、人が決めることを聞いているか
    pub fn human_flow(&self) -> bool {
        self.flow.as_ref().is_some_and(|f| matches!(f.status, crate::flow::FlowStatus::Asking { limit: true, .. }))
    }

    /// 人が画面で答えたのに、まだリードにも窓口にも知らせていないもの
    pub fn untold(&self) -> impl Iterator<Item = &crate::ask::Answer> {
        self.answers.iter().filter(|a| a.to_tell() && a.told.is_none())
    }

    /// セッション `from` がこのタスクのことを書いた文の、相対パスの基準。ふつうはその作業フォルダ `cwd`。それが、`from` の
    /// 入っているほかのタスク(`all` から探す)の worktree の中なら、このタスクの worktree
    pub fn path_base<'a>(&self, all: impl Iterator<Item = &'a TaskRec>, from: &str, cwd: Option<String>) -> String {
        let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let Some(cwd) = cwd else { return self.worktree.clone() };
        let (dir, own) = (real(&cwd), real(&self.worktree));
        let mut others = all.filter(|t| t.id != self.id && t.sessions.iter().any(|s| s == from));
        if !dir.starts_with(&own) && others.any(|t| dir.starts_with(real(&t.worktree))) {
            return self.worktree.clone();
        }
        cwd
    }

    /// PR の状態からみて、まだ片付けられない理由(残った変更は別に確かめる)。空なら片付けてよい
    pub fn pr_blockers(&self) -> Vec<String> {
        let id = &self.id;
        let mut why = Vec::new();
        if self.prs.is_empty() {
            if !self.done {
                why.push(format!(
                    "出す予定の PR が無い(PR を出すなら `garenne task pr plan --task {id}`、出さないタスクなら `garenne task done {id}`)"
                ));
            }
            return why;
        }
        why.extend(self.prs
            .iter()
            .filter_map(|p| {
                let n = p.n;
                match p.state {
                    PrState::NotCreated => Some(format!(
                        "PR {n}「{}」をまだ作っていない(作ったら `garenne task pr link {n} <PR> --task {id}`、やめるなら `garenne task pr drop {n} --task {id}`)",
                        p.title
                    )),
                    PrState::Open => Some(format!("PR {n} は開いている({})", p.url.as_deref().unwrap_or("-"))),
                    PrState::Closed => Some(format!(
                        "PR {n} はマージされずに閉じた。置き換えるなら `garenne task pr answer {n} --replace-with <題> --task {id}`、取りやめるなら `garenne task pr answer {n} --cancel --task {id}`"
                    )),
                    _ => None,
                }
            }));
        why
    }

    /// マージされずに閉じて取りやめた PR(その変更は、worktree と手元のブランチに取り残されている)
    pub fn stranded(&self) -> Vec<&PlannedPr> {
        self.prs.iter().filter(|p| p.state == PrState::Cancelled && p.url.is_some()).collect()
    }

    /// マージされた PR の head(worktree の commit が、これらに入っていれば届いている)
    pub fn merged_heads(&self) -> Vec<&str> {
        self.prs.iter().filter(|p| p.state == PrState::Merged).filter_map(|p| p.head.as_deref()).collect()
    }
}

fn from_created(id: &str, at_ms: u64, c: Created) -> TaskRec {
    TaskRec {
        id: id.to_string(),
        title: c.title,
        body: c.body,
        repo: c.repo,
        base: c.base,
        start: c.start,
        branch: c.branch,
        worktree: c.worktree,
        origin: c.origin,
        parent: c.parent,
        by: c.by,
        created_ms: at_ms,
        lead: None,
        past_leads: Vec::new(),
        sessions: Vec::new(),
        closed: false,
        closed_reason: None,
        closed_ms: None,
        prs: Vec::new(),
        done: false,
        discarded: None,
        decisions: Vec::new(),
        flow: None,
        past_flows: Vec::new(),
        worded: Vec::new(),
        left: None,
        clean_agreed: false,
        left_asked: 0,
        answers: Vec::new(),
        holds: Vec::new(),
        heard: Vec::new(),
        refused_merge: None,
        raised: Vec::new(),
        stops: Vec::new(),
        paused: None,
    }
}

/// 人が文で答えた質問 `ask` を、人に出し直した
fn came_back(t: &mut TaskRec, ask: &str, reply: Option<String>) {
    if let Some(h) = t.heard.iter_mut().find(|h| h.ask == ask) {
        (h.back, h.reply) = (true, reply);
    }
}

/// 上限まで落ちて止まったら書き留め、前に止まった段を通ったら、どうなったかを書く。`was` は、変わる前の聞いた回数
fn note_stop(t: &mut TaskRec, was: Option<u32>) {
    let Some(f) = &t.flow else { return };
    let end = |s: &Stop| match f.runs.last().filter(|r| r.step == s.step).and_then(|r| r.result) {
        Some(crate::flow::RunResult::Passed) => Some(StopEnd::Fixed),
        Some(crate::flow::RunResult::Waived) => Some(StopEnd::Waived),
        _ if f.status == crate::flow::FlowStatus::Stopped => Some(StopEnd::Quit),
        _ => None,
    };
    // 続けて止まったものも、通ったら一緒に閉じる
    t.stops.iter_mut().filter(|s| s.end.is_none()).for_each(|s| s.end = end(s));
    if f.at_limit() && was != Some(f.asked) {
        let ask = crate::ask::flow_id(&t.id, f.asked);
        let what = crate::ask_words::failed_at(f);
        t.stops.push(Stop { ask, ticket: f.ticket.clone(), step: f.at.clone(), what, end: None });
    }
}

/// タスクのプロジェクトの名前:枠を置くフォルダの名前(リポジトリのフォルダの名前。同じ名前の別のリポジトリとは
/// `-2` などで分けてある)
pub fn project_of(t: &TaskRec) -> String {
    Path::new(&t.worktree)
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
        .unwrap_or("unknown")
        .to_string()
}

/// 前にもらったマージの許しは、取り消されたとみる。人が言ったことは、残して足す
fn speak(t: &mut TaskRec, words: String, by: SpokeBy) {
    let r = t.refused_merge.get_or_insert_default();
    r.allowed = None;
    match by {
        SpokeBy::Human => {
            r.why = None;
            // 言い直したものは、後ろに置く
            r.said.retain(|w| *w != words);
            r.said.push(words);
        }
        SpokeBy::Recall => r.why = Some(words),
        SpokeBy::Tickets => r.tickets = Some(words).filter(|w| !w.is_empty()),
    }
    if r.said.is_empty() && r.why.is_none() && r.tickets.is_none() {
        t.refused_merge = None;
    }
    if let Some(f) = t.flow.as_mut() {
        f.consents.retain(|(c, _)| *c != crate::flow::Consent::Merge);
    }
}

/// 作ったあとの出来事を、メモリの姿に当てる(書くときと読み直すときで同じものを使う)
fn apply(t: &mut TaskRec, at_ms: u64, ev: Event) {
    match ev {
        Event::Created(_) => {}
        Event::Joined { session, lead } => apply_join(t, &session, lead),
        Event::Left { session } => {
            t.sessions.retain(|s| s != &session);
            if t.lead.as_deref() == Some(session.as_str()) {
                t.lead = None;
            }
        }
        Event::Closed { reason } => {
            t.closed = true;
            t.closed_ms = Some(at_ms);
            t.closed_reason = Some(reason);
        }
        Event::PrMarked { n, more } => {
            if let Some(p) = t.prs.iter_mut().find(|p| p.n == n) {
                p.more = Some(more);
            }
        }
        Event::PrPlanned { n, title, replaces, on, ticket, also, more } => {
            // まだ続けるので、片付けるつもりで聞いたことは無かったことにする(次に片付けるときに、聞き直す)
            t.left = None;
            t.clean_agreed = false;
            if !t.prs.iter().any(|p| p.n == n) {
                t.prs.push(PlannedPr {
                    n,
                    title,
                    body: None,
                    state: PrState::NotCreated,
                    url: None,
                    head: None,
                    replaces,
                    on,
                    ticket,
                    also,
                    more,
                    planned_ms: at_ms,
                    opened_ms: None,
                    settled_ms: None,
                });
            }
        }
        Event::PrStacked { n, on } => {
            if let Some(p) = t.prs.iter_mut().find(|p| p.n == n) {
                p.on = on;
            }
        }
        Event::PrWritten { n, title, body } => {
            if let Some(p) = t.prs.iter_mut().find(|p| p.n == n) {
                p.title = title.unwrap_or(std::mem::take(&mut p.title));
                p.body = Some(body);
            }
        }
        Event::PrLinked { n, url, state, head } => {
            if let Some(p) = t.prs.iter_mut().find(|p| p.n == n) {
                p.url = Some(url);
                p.turn(state, at_ms);
                p.head = head;
            }
        }
        Event::PrSeen { n, state, head } => {
            if let Some(p) = t.prs.iter_mut().find(|p| p.n == n) {
                p.turn(state, at_ms);
                // その PR への言葉は済んだ(次の PR に持ち越さない)
                if state == PrState::Merged && p.url.is_some() && p.url == t.flow.as_ref().and_then(|f| f.pr.clone()) {
                    t.refused_merge = None;
                }
                if state == PrState::Merged && p.url.is_some() {
                    let url = p.url.clone();
                    t.raised.retain(|c| c.pr != url);
                }
                if head.is_some() {
                    p.head = head;
                }
            }
        }
        Event::PrSettled { n, state } => {
            if let Some(p) = t.prs.iter_mut().find(|p| p.n == n) {
                p.turn(state, at_ms);
            }
        }
        Event::Done => t.done = true,
        Event::Flow { flow } => {
            // 始め直すと状態から消えるので、前のものを残す(画面で、前のチケットの工程も見せるため)
            if let (crate::flow::FlowEvent::Started { .. }, Some(f)) = (&flow, &t.flow) {
                // 前の流れで止まったままのものは、もう直らない(次の流れの同じ名前の段で、直ったとみなさない)
                t.stops.iter_mut().filter(|s| s.end.is_none()).for_each(|s| s.end = Some(StopEnd::Quit));
                t.past_flows.push(std::sync::Arc::new(f.clone()));
            }
            let raised = matches!(flow, crate::flow::FlowEvent::Raised { .. });
            let was = t.flow.as_ref().map(|f| f.asked);
            crate::flow::apply(&mut t.flow, at_ms, flow);
            note_stop(t, was);
            if let Some(ask) = t.flow.as_ref().filter(|_| raised).map(|f| crate::ask::flow_id(&t.id, f.asked)) {
                came_back(t, &ask, None);
            }
        }
        Event::Heard { ask, text, head } => {
            t.heard.retain(|h| h.ask != ask);
            t.heard.push(Heard { ask, text, at_ms, head, back: false, reply: None });
        }
        Event::Replied { ask, note } => came_back(t, &ask, Some(note)),
        // 効くのは、人の答えと一緒に書いたものだけ(下の Answered)。前の版が答え無しで書いたものは、聞き直す
        Event::Discarded { .. } => {}
        Event::LeftFound { digest, items } => {
            t.left_asked += 1;
            let same = t.left.as_ref().filter(|l| l.items == items).map_or(0, |l| l.same + 1);
            t.left = Some(Left { asked: t.left_asked, digest, items, at_ms, same, keep: false, raised: None });
        }
        // 別の質問に書いた文は残す(もう聞いていないものは捨てる)
        Event::Worded(w) => {
            let open: Vec<String> = t.asks().into_iter().map(|a| a.id).collect();
            t.worded.retain(|x| x.ask != w.ask && open.contains(&x.ask));
            t.worded.push(w);
        }
        Event::LeftRaised { note } => {
            if let Some(l) = t.left.as_mut() {
                l.raised = Some(note);
            }
            if let Some(ask) = t.left.as_ref().map(|l| crate::ask::left_id(&t.id, l.asked)) {
                came_back(t, &ask, None);
            }
        }
        Event::LeftKept { digest } => {
            match t.left.as_mut().filter(|l| l.digest == digest) {
                Some(l) => l.keep = true,
                // 捨ててよいと答えたあとに消えた変更を、残すに変えた。覚えておき、同じ様子に戻っても聞かない
                None => {
                    let asked = t.left_asked;
                    t.left = Some(Left { asked, digest, items: Vec::new(), at_ms, same: 0, keep: true, raised: None });
                }
            }
            // 残すと答えたら、前に(別の様子に)捨ててよいと答えていても、もう効かない
            t.discarded = None;
            t.clean_agreed = false;
        }
        Event::LeftGone => t.left = None,
        Event::Answered { answer, then } => {
            // 捨てるのは、人の答えだけ(前の版でリードや窓口が自分で決めたものは、読み直しても効かせず、聞き直す)
            let agreed = answer.choice == crate::ask::DISCARD && (answer.screen || answer.said.is_some());
            t.clean_agreed |= agreed;
            // 次のどれかなら、前にもらったマージの許しは取り消されたとみる:人がやめた・許しを待つ質問に許す以外の答えをした・どの質問にでも言葉を添えた
            // (言葉にマージのことが書いてあるかは、本体には分からない)
            let human = answer.by.is_none() || answer.screen || answer.said.is_some();
            let flow = t.flow.as_ref().filter(|f| answer.ask == crate::ask::flow_id(&t.id, f.asked));
            // 選んだものに要る文(置き換えた PR の題など)は、人の言葉ではない
            let text = answer.text.as_ref().filter(|_| answer.choice == crate::ask::OTHER);
            let words = answer.said.as_ref().or(text).or(answer.note.as_ref());
            // マージそのものを許した答えは、その commit への人の決めたこと
            let merges = answer.choice == crate::ask::ALLOW && flow.is_some_and(|f| f.allows_merge());
            let head =
                flow.and_then(|f| f.asked_commit().or(f.sent.as_ref().map(|(_, h)| h.as_str()))).map(String::from);
            let refused = flow.is_some_and(|f| f.wants_consent()) && answer.choice != crate::ask::ALLOW;
            if human && !merges && (answer.choice == "stop" || words.is_some() || refused) {
                let words = words.unwrap_or(&answer.label).clone();
                speak(t, format!("人が「{words}」と答えた"), SpokeBy::Human);
            }
            // 前に口を出していたことは残し、そのあとでマージしてよいと言った commit を添える
            if let Some(r) = t.refused_merge.as_mut().filter(|_| human && merges) {
                r.allowed = head;
            }
            t.answers.push(answer);
            for ev in then {
                match ev {
                    Event::Discarded { digest } if agreed => t.discarded = Some(digest),
                    ev => apply(t, at_ms, ev),
                }
            }
        }
        Event::Paused { by, reason, human } => t.paused = Some(Paused { at_ms, by, reason, human }),
        Event::Unpaused { .. } => {
            t.paused = None;
            // 中断で止めた段の流し直しを、サーバーが続けて落ちたことに数えない
            if let Some(f) = &mut t.flow {
                f.cut = 0;
            }
        }
        Event::Spoke { words, by } => speak(t, words, by),
        Event::RaisedByReview { why, branch } => {
            for why in why {
                if !t.raised.iter().any(|c| c.why == why && c.branch == branch) {
                    t.raised.push(Concern { why, branch: branch.clone(), pr: None });
                }
            }
        }
        Event::RaisedOn { branch, url } => {
            t.raised.iter_mut().filter(|c| c.branch.as_ref() == Some(&branch)).for_each(|c| c.pr = Some(url.clone()));
        }
        Event::AnswerTold { ask, n, told } => {
            let mine = t.answers.iter_mut().enumerate().filter(|(i, a)| n.map_or(a.ask == ask, |n| n == *i));
            mine.for_each(|(_, a)| a.told = Some(told.clone()));
        }
        Event::Held { n, why, by } => t.holds.push(Hold { n, why, by, at_ms, done: None }),
        Event::HoldDone { n, head, note, by } => {
            t.holds.iter_mut().filter(|h| h.n == n).for_each(|h| {
                h.done = Some(HoldDone { at_ms, head: head.clone(), by: by.clone(), note: note.clone() })
            });
        }
        Event::Decided { id, title, body, by, role, scope } => {
            if !t.decisions.iter().any(|d| d.id == id) {
                t.decisions.push(Decision { id, title, body, by, role, scope, at_ms });
            }
        }
    }
}

fn apply_join(t: &mut TaskRec, session: &str, lead: bool) {
    if !t.sessions.iter().any(|s| s == session) {
        t.sessions.push(session.to_string());
    }
    if lead && let Some(old) = t.lead.replace(session.to_string()).filter(|old| old != session) {
        t.past_leads.push(old);
        t.past_leads.retain(|s| s != session);
    }
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line<Event>>(raw, Some(LINE_VERSION))
}

/// 決定の索引の1行を、この版の本体が読めるか
pub(crate) fn check_decision(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<IndexedDecision>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line<Event>>(LINE_VERSION)
}

pub(crate) fn decision_shape() -> crate::records::Form {
    crate::records::of::<IndexedDecision>(LINE_VERSION)
}

/// 記録から、PR と質問の出来事を読み出す([`crate::since`])。1行ずつ当てて、前と後の様子を比べる(どの種類の行で変わっても、
/// 答えと一緒に書いた続きで変わっても、漏らさないように)
pub(crate) fn facts(
    id: &str,
    raw: &[u8],
    copies: &mut crate::since::Copies,
    names: &mut BTreeMap<String, crate::since::Work>,
) -> Result<Vec<crate::since::Fact>> {
    use crate::flow::RunResult;
    use crate::since::{Did, Fact, Thing, Within};
    let mut out = Vec::new();
    // 前の行までの、段の終わり方・聞いていること(と、人の番か)と、段の名前
    let mut ran: Vec<(u32, Option<RunResult>)> = Vec::new();
    let mut asks: Vec<(bool, crate::ask::Ask)> = Vec::new();
    let mut steps: BTreeMap<(u64, String), String> = BTreeMap::new();
    let mut rec: Option<TaskRec> = None;
    for (line, l) in crate::since::rows::<Line<Event>>(&format!("tasks/{id}"), raw, LINE_VERSION, &mut out) {
        let at_ms = l.at_ms;
        let Some(t) = rec.as_mut() else {
            if let Event::Created(c) = l.ev {
                let (thing, title) = (Thing::Task(id.into()), c.title.clone());
                let within = Within::of(Some(id.into()), None);
                out.push(Fact { line, at_ms, thing, did: Did::TaskStarted, title, note: None, within });
                rec = Some(from_created(id, at_ms, c));
                continue;
            }
            bail!("{line} 行目が、作る前にある");
        };
        if matches!(l.ev, Event::Created(_)) {
            bail!("{line} 行目で、作り直している");
        }
        let prs: BTreeMap<u32, PrState> = t.prs.iter().map(|p| (p.n, p.state)).collect();
        // 人の番か(リードに任せているあいだと、返事を待つあいだは違う)。だれも動かないので時間がたって人に出したことは、記録に
        // 無いので分からない
        let turns = |t: &TaskRec| -> Vec<_> { t.asks().into_iter().map(|a| (t.quiet(&a.id).is_none(), a)).collect() };
        let answered = t.answers.len();
        let (done, closed) = (t.done, t.closed);
        apply(t, at_ms, l.ev);
        // どのチケットのものかも添える(1つのタスクで、チケットをいくつも受けることがある)
        let mut add = |thing, did, title: &str, note, ticket: Option<&String>| {
            let within = Within::of(Some(id.into()), ticket.cloned());
            out.push(Fact { line, at_ms, thing, did, title: title.to_string(), note, within });
        };
        if t.done && !done {
            add(Thing::Task(id.into()), Did::TaskDone, &t.title, None, None);
        }
        if t.closed && !closed {
            add(Thing::Task(id.into()), Did::TaskClosed, &t.title, t.closed_reason.clone(), None);
        }
        for p in &t.prs {
            let was = prs.get(&p.n).copied().unwrap_or(PrState::NotCreated);
            let did = match p.state {
                _ if was == p.state => continue,
                // 予定に戻すことは無い
                PrState::NotCreated => continue,
                PrState::Open => Did::PrOpened,
                PrState::Merged => Did::PrMerged,
                PrState::Closed => Did::PrClosed,
                PrState::Superseded | PrState::Cancelled => Did::PrDropped,
            };
            let pr = p.url.clone().unwrap_or_else(|| format!("{id}#{}", p.n));
            add(Thing::Pr(pr), did, &p.title, None, p.ticket.as_ref());
        }
        for a in &t.answers[answered.min(t.answers.len())..] {
            let said = a.text.as_ref().unwrap_or(&a.label);
            add(Thing::Ask(a.ask.clone()), Did::Answered, &a.question, Some(said.clone()), None);
        }
        let now = turns(t);
        let done = &t.answers[answered.min(t.answers.len())..];
        for (_, a) in asks.iter().filter(|(_, a)| !now.iter().any(|(_, b)| b.id == a.id)) {
            if !done.iter().any(|d| d.ask == a.id) {
                add(Thing::Ask(a.id.clone()), Did::AskGone, &a.question, None, a.ticket.as_ref());
            }
        }
        for (human, a) in &now {
            // 同じ ID のまま、返事を添えて出し直したものと、リードが人に上げたものも、聞いたとする
            let did = match (asks.iter().find(|(_, b)| b.id == a.id), human) {
                (None | Some((false, _)), true) => Did::Asked,
                (None, false) => Did::AskedAgent,
                (Some(_), _) => continue,
            };
            add(Thing::Ask(a.id.clone()), did, &a.question, None, a.ticket.as_ref());
        }
        // あとから足した種類なので、1行の中では、いちばん後ろに並べる(crate::since の KINDS)
        // 段は、始まりと終わりだけを出す(途中の、だれに知らせたか・どのプロセスかなどは、段の様子を変えない)
        let runs: &[crate::flow::StepRun] = t.flow.as_ref().map_or(&[], |f| &f.runs);
        // ほとんどの行では変わらないので、先に比べる
        let changed = !runs.iter().map(|r| (r.n, r.result)).eq(ran.iter().copied());
        for r in runs.iter().filter(|_| changed) {
            let was = ran.binary_search_by_key(&r.n, |(n, _)| *n).ok().map(|i| ran[i].1);
            if was == Some(r.result) {
                continue;
            }
            let Some(f) = &t.flow else { continue };
            let title = steps.entry((f.started_ms, r.step.clone()));
            let title = title.or_insert_with(|| crate::ask_words::step_name(&f.def, &r.step));
            // 同じ名前の段でも、チケットが違えば別のもの
            let thing = Thing::Step(match &f.ticket {
                Some(k) => format!("{id}/{k}/{}", r.step),
                None => format!("{id}/{}", r.step),
            });
            if was.is_none() {
                add(thing.clone(), Did::StepStarted, title, None, f.ticket.as_ref());
            }
            let did = match r.result {
                None => continue,
                Some(RunResult::Passed) => Did::StepPassed,
                Some(RunResult::Failed) => Did::StepFailed,
                Some(RunResult::Skipped | RunResult::Waived) => Did::StepSkipped,
                Some(RunResult::Interrupted | RunResult::Void) => Did::StepCut,
            };
            let note = r.note.as_ref().and_then(|n| n.lines().next()).map(String::from);
            add(thing, did, title, note, f.ticket.as_ref());
        }
        if changed {
            ran = runs.iter().map(|r| (r.n, r.result)).collect();
        }
        asks = now;
    }
    let work = |t: &TaskRec| crate::since::Work { title: t.title.clone(), repo: crate::since::repo_name(&t.repo) };
    names.extend(rec.iter().map(|t| (id.to_string(), work(t))));
    copies.extend(rec.iter().flat_map(|t| t.answers.iter().map(|a| a.notice(&t.id, &t.title))));
    Ok(out)
}

fn load_one(id: &str, path: &Path) -> Result<Option<TaskRec>> {
    let Some(buf) = read_repaired(path)? else { return Ok(None) };
    parse(id, path, &buf, |what| eprintln!("garenne: {what}"))
}

/// 記録の中身から、タスクを組み立てる。飛ばした行は `skipped` に渡す
pub(crate) fn parse(id: &str, path: &Path, buf: &[u8], skipped: impl Fn(String)) -> Result<Option<TaskRec>> {
    let mut rec: Option<TaskRec> = None;
    for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
        // 読めない行と版の違う行は飛ばす(セッションの記録と同じ。新しい版の本体が書いた行があっても立ち上がるように)
        let line: Line<Event> = match serde_json::from_slice(raw) {
            Ok(l) => l,
            Err(e) => {
                skipped(format!("{} の {} 行目を飛ばす: {e}", path.display(), i + 1));
                continue;
            }
        };
        if line.v != LINE_VERSION {
            skipped(format!("{} の {} 行目は版が違うので飛ばす: {}", path.display(), i + 1, line.v));
            continue;
        }
        match (line.ev, rec.as_mut()) {
            (Event::Created(c), None) => rec = Some(from_created(id, line.at_ms, c)),
            (Event::Created(_), Some(_)) => bail!("{} の {} 行目で、作り直している", path.display(), i + 1),
            (_, None) => bail!("{} の {} 行目が、作る前にある", path.display(), i + 1),
            (ev, Some(t)) => apply(t, line.at_ms, ev),
        }
    }
    Ok(rec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created(n: &str) -> Created {
        Created {
            title: format!("題 {n}"),
            body: None,
            repo: "/r".into(),
            base: "main".into(),
            start: "origin/main".into(),
            branch: format!("o/{n}"),
            worktree: format!("/w/slot-{n}"),
            origin: None,
            parent: None,
            by: None,
        }
    }

    #[test]
    fn a_stack_follows_replaced_and_dropped_prs() {
        let pr = |n, state, on, replaces| PlannedPr {
            n,
            title: n.to_string(),
            body: None,
            state,
            url: None,
            head: None,
            replaces,
            on,
            ticket: None,
            also: Vec::new(),
            more: None,
            planned_ms: 0,
            opened_ms: None,
            settled_ms: None,
        };
        let mut t: TaskRec = serde_json::from_value(serde_json::json!({
            "id": "t-1", "title": "x", "repo": "/r", "base": "main", "start": "origin/main", "branch": "b",
            "worktree": "/w", "sessions": [], "created_ms": 0, "prs": [], "decisions": [], "closed": false
        }))
        .unwrap();
        // 1 は 5 に置き換え、2 は取りやめた
        t.prs = vec![
            pr(1, PrState::Superseded, None, None),
            pr(2, PrState::Cancelled, Some(1), None),
            pr(3, PrState::Open, Some(2), None),
            pr(4, PrState::Open, Some(3), None),
            pr(5, PrState::Merged, None, Some(1)),
        ];
        let below = |i: usize| t.lowers(&t.prs[i]).iter().map(|p| p.n).collect::<Vec<_>>();
        assert_eq!((below(3), below(2), below(4)), (vec![3, 5], vec![5], vec![]));
        // PR を作ってから取りやめたものは残る
        let mut made = t.clone();
        made.prs[1].url = Some("u".into());
        assert_eq!(made.lowers(&made.prs[2]).iter().map(|p| p.n).collect::<Vec<_>>(), [2, 5]);
        assert!(t.stack_blocker(&t.prs[2]).is_none() && t.stack_blocker(&t.prs[3]).unwrap().contains("PR 3「3」の上"));
        assert!(made.stack_blocker(&made.prs[2]).unwrap().contains("stack 3 --none"));
        // 取りやめたものの下がまだ開いていれば、外させずに、付け直させる
        made.prs[4].state = PrState::Open;
        assert!(made.stack_blocker(&made.prs[2]).unwrap().contains("stack 3 --on 5"));
    }

    #[test]
    fn every_open_task_of_a_lead_goes_to_the_new_one() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-hand-over-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let add = |t: &mut Tasks, n: &str| {
            let id = t.mint_id().unwrap();
            t.create(&id, created(n)).unwrap().id
        };
        let (a, b, done, other) = (add(&mut t, "1"), add(&mut t, "2"), add(&mut t, "3"), add(&mut t, "4"));
        t.join(&done, "old", true).unwrap();
        t.close(&done, "x").unwrap();
        t.join(&a, "old", true).unwrap();
        t.take(&b, "old").unwrap();
        t.join(&other, "busy", true).unwrap();
        // 別の開いているタスクに入っているものには、持たせない
        assert!(t.hand_over("old", "busy").unwrap().is_empty());
        // 1つめだけ替えたところで止まっていても、残りを替える
        t.record(&a, Event::Joined { session: "new".into(), lead: true }).unwrap();
        assert_eq!(t.hand_over("old", "new").unwrap().len(), 1);
        for t in [&t, &Tasks::load(&d).unwrap()] {
            let lead = |id: &String| t.get(id).unwrap().lead.clone().unwrap();
            assert_eq!([&a, &b, &done, &other].map(lead), ["new", "new", "old", "busy"]);
            assert_eq!([&a, &b, &done].map(|id| t.get(id).unwrap().past_leads.concat()), ["old", "old", ""]);
        }
        let of = |told, to| t.get(&a).unwrap().reaches(told, to);
        assert!(of("old", "new") && of("new", "new") && !of("new", "old") && !of("busy", "new") && !of("old", "desk"));
        // 開いているタスクが残っていなければ、渡すものは無い
        assert!(!t.can_hand_over("old", "free"));
        // 1つめだけを替えたところで止まり、そのあいだに会話がさらに移っても、両方を替える
        t.record(&a, Event::Joined { session: "next".into(), lead: true }).unwrap();
        assert_eq!(t.hand_over("new", "last").unwrap().len(), 1);
        assert_eq!(t.hand_over("next", "last").unwrap().len(), 1);
        assert_eq!([&a, &b].map(|id| t.get(id).unwrap().lead.clone().unwrap()), ["last", "last"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn tasks_are_read_back_after_a_restart() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        assert!(valid_task_id(&a), "{a}");
        t.create(&a, created("1")).unwrap();
        t.join(&a, "claude-aaaaaa", true).unwrap();
        t.join(&a, "claude-bbbbbb", false).unwrap();
        let b = t.mint_id().unwrap();
        t.create(&b, created("2")).unwrap();
        // 1つのセッションは1つのタスクにだけ入る
        assert!(t.join(&b, "claude-bbbbbb", false).is_err());
        t.close(&b, "タスクリードを立てられなかった").unwrap();
        assert_eq!(t.used_worktrees(), [PathBuf::from("/w/slot-1")].into());

        // 途中で切れた最後の行は捨てて読み直す
        let path = d.join("tasks").join(&a).join("events.jsonl");
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"{\"v\":1,\"at_ms\":1,\"t\":\"clo").unwrap();

        // 立てる途中で止まった(リードのいない)タスクと、読めない行のあるタスク
        let c = t.mint_id().unwrap();
        t.create(&c, created("3")).unwrap();
        let bad = d.join("tasks").join(&b).join("events.jsonl");
        let mut f2 = std::fs::OpenOptions::new().append(true).open(&bad).unwrap();
        std::io::Write::write_all(&mut f2, b"not json\n{\"v\":9,\"at_ms\":1,\"t\":\"closed\",\"reason\":\"x\"}\n")
            .unwrap();

        let again = Tasks::load(&d).unwrap();
        // リードのいないタスクは、読み直しただけでは終わりにしない(本体が動いているリードを探して決める)
        assert!(!again.get(&c).unwrap().closed);
        let ra = again.get(&a).unwrap();
        assert_eq!(ra.lead.as_deref(), Some("claude-aaaaaa"));
        assert_eq!(ra.sessions, ["claude-aaaaaa", "claude-bbbbbb"]);
        assert!(!ra.closed);
        assert_eq!(again.here("claude-bbbbbb", None).unwrap().map(|t| t.id.as_str()), Some(a.as_str()));
        let rb = again.get(&b).unwrap();
        assert!(rb.closed);
        assert_eq!(rb.closed_reason.as_deref(), Some("タスクリードを立てられなかった"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_late_answer_does_not_stop_a_flow_that_went_on() {
        use crate::flow::{FlowEvent, FlowStatus};
        let d = std::env::temp_dir().join(format!("garenne-tasks-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        t.create(&a, created("1")).unwrap();
        let start = FlowEvent::Started {
            name: "x".into(),
            def: "".into(),
            first: "s".into(),
            ticket: None,
            named: false,
            work: None,
        };
        t.flow(&a, |_| Ok(Some(start))).unwrap();
        t.flow(&a, |_| Ok(Some(FlowEvent::Asked { reason: "r".into(), limit: false, head: None }))).unwrap();
        let to = |n: u32| Answering { ask: Some(format!("{a}/flow-{n}")), screen: true, ..Default::default() };
        t.answer_flow(&a, to(1), "retry", FlowEvent::Retried).unwrap();
        assert!(t.answer_flow(&a, to(1), "stop", FlowEvent::Stopped).is_err());
        t.flow(&a, |_| Ok(Some(FlowEvent::Asked { reason: "r".into(), limit: false, head: None }))).unwrap();
        assert!(t.answer_flow(&a, to(1), "stop", FlowEvent::Stopped).is_err());
        let r = t.answer_flow(&a, to(2), "stop", FlowEvent::Stopped).unwrap();
        assert_eq!((r.answers.len(), r.flow.unwrap().status), (2, FlowStatus::Stopped));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 中断で止めた段は、何度解いても流し直す(サーバーが続けて落ちたことに数えて、質問にしない)
    #[test]
    fn a_step_is_run_again_however_often_its_task_is_paused() {
        use crate::flow::{Action, FlowEvent};
        let d = std::env::temp_dir().join(format!("garenne-tasks-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        t.create(&a, created("1")).unwrap();
        let start = FlowEvent::Started {
            name: "x".into(),
            def: "description = \"x\"\n[[step]]\nid = \"s\"\nkind = \"script\"\nrun = [\"true\"]\n".into(),
            first: "s".into(),
            ticket: None,
            named: false,
            work: None,
        };
        t.flow(&a, |_| Ok(Some(start))).unwrap();
        let action = |t: &Tasks| t.get(&a).unwrap().flow.as_ref().unwrap().action();
        for n in 1..6 {
            assert!(matches!(action(&t), Some(Action::Script(_))), "{n} 回目: {:?}", action(&t));
            t.flow(&a, |_| Ok(Some(FlowEvent::Run { n, head: "h".into(), to: None }))).unwrap();
            t.pause(&a, None, None, None).unwrap();
            t.unpause(&a, None, None).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 待ち始めは記録から決まる(立て直しても変わらず、人に出していたあいだは数えない)
    #[test]
    fn a_wait_is_counted_from_when_the_question_was_hidden() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        t.create(&a, created("1")).unwrap();
        t.plan(&a, "一つ目", None, None).unwrap();
        let ask = crate::ask::pr_id(&a, 1);
        t.link(&a, 1, "https://github.com/o/r/pull/1", PrState::Open, None).unwrap();
        assert_eq!(t.get(&a).unwrap().quiet_since(&ask), None);
        let r = t.seen(&a, 1, PrState::Closed, None).unwrap();
        let closed = r.prs[0].settled_ms;
        assert!(closed.is_some() && r.quiet_since(&ask) == closed);
        std::thread::sleep(std::time::Duration::from_millis(5));
        // 閉じたまま head だけが変わっても、聞き直して立て直しても、初めに見た時刻のまま
        t.seen(&a, 1, PrState::Closed, Some("h".into())).unwrap();
        let mut t = Tasks::load(&d).unwrap();
        assert_eq!(t.get(&a).unwrap().quiet_since(&ask), closed);
        // あとから付けた条件は、付けたときから数える
        let r = t.hold(&a, "スクショの確認", None).unwrap();
        assert!(r.quiet_since(&ask) == Some(r.holds[0].at_ms) && r.quiet_since(&ask) > closed);
        // 開き直されたら、忘れる
        assert_eq!(t.seen(&a, 1, PrState::Open, None).unwrap().prs[0].settled_ms, None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn planned_prs_decide_when_a_task_can_be_cleaned() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-prs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        t.create(&a, created("1")).unwrap();
        // 予定が無ければ片付けない(PR を出さないなら、完了と決める)
        assert_eq!(t.get(&a).unwrap().blockers().len(), 1);
        t.plan(&a, "一つ目", None, None).unwrap();
        t.plan(&a, "二つ目", None, None).unwrap();
        assert!(t.done(&a).is_err(), "予定があるのに完了と決めない");
        assert_eq!(t.get(&a).unwrap().blockers().len(), 2);
        let u1 = "https://github.com/o/r/pull/1";
        t.link(&a, 1, u1, PrState::Open, Some("h1".into())).unwrap();
        assert!(t.link(&a, 1, u1, PrState::Open, None).is_err(), "結び直さない");
        assert!(t.link(&a, 2, u1, PrState::Open, None).is_err(), "同じ PR を2つの予定に結び付けない");
        // 閉じていない PR には答えない
        let me = Answering::default;
        assert!(t.answer(&a, 1, None, me()).is_err());
        t.seen(&a, 1, PrState::Merged, Some("h1b".into())).unwrap();
        // マージされたあとの様子は、もう変えない
        t.seen(&a, 1, PrState::Open, None).unwrap();
        assert_eq!(t.get(&a).unwrap().prs[0].state, PrState::Merged);
        assert_eq!(t.get(&a).unwrap().merged_heads(), ["h1b"]);
        // 2つ目が未作成なので、まだ片付けない
        assert_eq!(t.get(&a).unwrap().blockers().len(), 1);
        let u2 = "https://github.com/o/r/pull/2";
        t.link(&a, 2, u2, PrState::Open, None).unwrap();
        t.seen(&a, 2, PrState::Closed, None).unwrap();
        assert!(t.drop_plan(&a, 2).is_err(), "作ったものは予定から取りやめない");
        // 閉じた PR を置き換えると、置き換え先が予定に入る
        let asks = t.get(&a).unwrap().asks();
        assert_eq!(asks.iter().map(|x| x.id.clone()).collect::<Vec<_>>(), [format!("{a}/pr-2")]);
        let other = Answering { ask: Some(format!("{a}/pr-9")), ..Default::default() };
        assert!(t.answer(&a, 2, None, other).is_err(), "違うものへの答えは通さない");
        let r = t
            .answer(&a, 2, Some("三つ目"), Answering { by: Some("claude-llllll".into()), ..Default::default() })
            .unwrap();
        assert!(r.asks().is_empty());
        let got = &r.answers[0];
        assert_eq!((got.choice.as_str(), got.text.as_deref()), ("replace", Some("三つ目")));
        assert_eq!(got.by.as_deref(), Some("claude-llllll"));
        assert_eq!(r.prs[1].state, PrState::Superseded);
        assert_eq!((r.prs[2].n, r.prs[2].replaces, r.prs[2].state), (3, Some(2), PrState::NotCreated));
        assert_eq!(r.blockers().len(), 1);
        assert!(r.stranded().is_empty());
        // 置き換え先も閉じて、取りやめる
        t.link(&a, 3, "https://github.com/o/r/pull/3", PrState::Closed, None).unwrap();
        let r = t.answer(&a, 3, None, me()).unwrap();
        assert!(r.blockers().is_empty());
        assert_eq!(r.stranded().iter().map(|p| p.n).collect::<Vec<_>>(), [3]);
        // 残った変更:残すと答えたら、様子が変わるか、人やリードが頼むまで聞き直さない
        let ids = |t: &Tasks| t.get(&a).unwrap().asks().into_iter().map(|x| x.id).collect::<Vec<_>>();
        let left = |n: u32| [format!("{a}/left-{n}")];
        let to = |n: u32| Answering {
            ask: Some(format!("{a}/left-{n}")),
            said: Some("捨てて".into()),
            ..Default::default()
        };
        t.found_left(&a, "abc", vec!["変更: x".into()], false, 0).unwrap();
        assert_eq!(ids(&t), left(1));
        assert_eq!(t.keep(&a, me()).unwrap().answers.len(), 3);
        t.found_left(&a, "abc", vec!["変更: x".into()], false, 0).unwrap();
        assert!(ids(&t).is_empty());
        t.found_left(&a, "abc", vec!["変更: x".into()], true, 0).unwrap();
        assert_eq!(ids(&t), left(2));
        // 前に聞いたものへの遅れた答えは、様子が同じでも当てない
        assert!(t.discard(&a, "abc", to(1)).is_err());
        t.found_left(&a, "def", vec!["変更: y".into()], false, 0).unwrap();
        assert_eq!(ids(&t), left(3));
        assert!(t.discard(&a, "ghi", to(3)).is_err(), "聞いたときから変わった");
        // 捨てるのは、人の言葉か画面での答えだけ。上げるのは、今聞いているものだけ
        let quiet = |t: &Tasks, n: u32| t.get(&a).unwrap().quiet(&left(n)[0]).is_some();
        for by in [None, Some("claude-llllll".to_string())] {
            assert!(t.discard(&a, "def", Answering { by, ask: to(3).ask, ..Default::default() }).is_err());
        }
        assert!(t.raise_left(&a, &left(2)[0], Some("要らない".into())).is_err());
        assert!(t.raise_left(&a, &left(3)[0], Some(" ".into())).is_err() && quiet(&t, 3));
        let r = t.raise_left(&a, &left(3)[0], Some("y は試し書き".into())).unwrap();
        assert!(!quiet(&t, 3) && r.asks()[0].background.as_ref().unwrap().contains("y は試し書き"));
        let r = t.discard(&a, "def", to(3)).unwrap();
        assert_eq!((r.discarded.as_deref(), r.asks().len(), r.answers.len()), (Some("def"), 0, 4));
        // 読み直しても、答えとその続きは同じ
        assert_eq!(Tasks::load(&d).unwrap().get(&a).unwrap(), &r);
        // 片付く前なら、残すに変えられる
        assert_eq!(t.keep(&a, me()).unwrap().discarded, None);
        // 残すと答えたら、別の様子に捨ててよいと答えていても効かない
        t.found_left(&a, "one", vec!["変更: z".into()], false, 0).unwrap();
        t.discard(&a, "one", to(4)).unwrap();
        t.found_left(&a, "two", vec!["変更: z2".into()], false, 0).unwrap();
        assert!(ids(&t) == left(5) && quiet(&t, 5), "変わったものは、まずタスクリードが見直す");
        assert_eq!(t.keep(&a, me()).unwrap().discarded, None);
        t.found_left(&a, "one", vec!["変更: z".into()], false, 0).unwrap();
        assert_eq!(ids(&t), left(6));
        assert!(t.left_gone(&a).unwrap().asks().is_empty());
        // 聞く前には、人の言葉があっても決められない
        let said = || Answering { said: Some("捨てて".into()), ..Default::default() };
        assert!(t.discard(&a, "pre", said()).is_err());
        // 捨ててよいと答えて消えた変更を残すに変えたら、同じ様子に戻っても聞かない
        t.found_left(&a, "pre", vec!["変更: p".into()], false, 0).unwrap();
        t.discard(&a, "pre", said()).unwrap();
        t.left_gone(&a).unwrap();
        t.keep(&a, me()).unwrap();
        t.found_left(&a, "pre", vec!["変更: p".into()], false, 0).unwrap();
        assert!(ids(&t).is_empty());
        // 同じ顔ぶれのまま中身が変わり続けるなら、1度目だけすぐ聞き直す(頼まれたら、いつでも聞き直す)
        let mut log = |s: &str, again| t.found_left(&a, s, vec!["変更: dev.log".into()], again, 0).unwrap().left_asked;
        assert_eq!([log("l1", false), log("l2", false), log("l3", false), log("l4", true)], [8, 9, 9, 10]);
        // 捨ててよいと答えたあとに変わったら、間を空けずに聞き直す
        t.discard(&a, "l4", said()).unwrap();
        t.found_left(&a, "l5", vec!["変更: dev.log".into()], false, 0).unwrap();
        assert_eq!(ids(&t), left(11));
        // 片付けるつもりだと答えたことは、変更が消えても覚えていて、残す・続けると分かったら忘れる
        assert!(t.left_gone(&a).unwrap().clean_agreed);
        t.found_left(&a, "l6", vec!["変更: q".into()], false, 0).unwrap();
        assert!(!t.keep(&a, me()).unwrap().clean_agreed);
        // 前の版で、人の答え無しに捨てると決めた記録は、効かせない
        let by = |by: &str| crate::ask::Answer {
            by: Some(by.into()),
            choice: crate::ask::DISCARD.into(),
            said: None,
            screen: false,
            ..t.get(&a).unwrap().answers.last().unwrap().clone()
        };
        let old = Event::Answered { answer: by("claude-llllll"), then: vec![Event::Discarded { digest: "l6".into() }] };
        for ev in [Event::Discarded { digest: "l6".into() }, old] {
            let r = t.record(&a, ev).unwrap();
            assert_eq!((r.discarded.as_ref(), r.clean_agreed), (None, false));
        }

        // PR を出さないタスク
        let b = t.mint_id().unwrap();
        t.create(&b, created("2")).unwrap();
        t.done(&b).unwrap();
        assert!(t.plan(&b, "やっぱり", None, None).is_err());
        assert!(t.get(&b).unwrap().blockers().is_empty());
        // まだ作っていない予定は取りやめられる
        let c = t.mint_id().unwrap();
        t.create(&c, created("3")).unwrap();
        t.plan(&c, "やめる", None, None).unwrap();
        t.drop_plan(&c, 1).unwrap();
        assert!(t.get(&c).unwrap().blockers().is_empty());
        t.close(&c, "片付けた").unwrap();
        assert!(t.plan(&c, "終わったあと", None, None).is_err());

        // 読み直しても同じ姿になる
        let again = Tasks::load(&d).unwrap();
        for id in [&a, &b, &c] {
            assert_eq!(again.get(id), t.get(id));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_pause_is_kept_until_the_task_goes_on() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        t.create(&a, created("1")).unwrap();
        let some = |s: &str| Some(s.to_string());

        let first = t.pause(&a, some("claude-desk00"), some("急ぎを先に"), some("止めておいて")).unwrap().paused;
        let p = first.clone().unwrap();
        assert!(p.at_ms > 0);
        assert_eq!(
            (p.by.as_deref(), p.reason.as_deref(), p.human.as_deref()),
            (Some("claude-desk00"), Some("急ぎを先に"), Some("止めておいて"))
        );
        // もう一度頼んでも、初めの記録のまま
        let writes = t.writes();
        assert_eq!(t.pause(&a, None, some("別のわけ"), None).unwrap().paused, first);
        assert_eq!(t.writes(), writes);
        assert!(!t.get(&a).unwrap().closed);
        // サーバーを始め直しても残る
        let mut t = Tasks::load(&d).unwrap();
        assert_eq!(t.get(&a).unwrap().paused, first);

        // 解いたら消え、始め直しても戻らない。中断していないものを解いても、何も書かない
        assert_eq!(t.unpause(&a, None, None).unwrap().paused, None);
        let writes = t.writes();
        t.unpause(&a, None, None).unwrap();
        assert_eq!(t.writes(), writes);
        let mut t = Tasks::load(&d).unwrap();
        assert_eq!(t.get(&a).unwrap().paused, None);
        // また中断できる
        assert_eq!(t.pause(&a, None, None, None).unwrap().paused.unwrap().reason, None);

        // 終わったタスクと、無いタスクは中断できない
        t.close(&a, "片付けた").unwrap();
        assert!(t.pause(&a, None, None, None).is_err());
        assert!(t.pause("t-nothing", None, None, None).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn decisions_are_kept_in_the_task_and_indexed_by_project() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-dec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        let mut c = created("1");
        c.worktree = "/w/proj/slot-1".into();
        t.create(&a, c).unwrap();
        let d1 = t
            .decide(
                &a,
                "枠を使い回す",
                Some("依存を残すため".into()),
                "claude-aaaaaa",
                Some("lead".into()),
                Some("craft".into()),
            )
            .unwrap();
        assert!(d1.id.starts_with("d-"), "{d1:?}");
        let d2 = t.decide(&a, "ブランチの名前", None, "claude-bbbbbb", Some("desk".into()), None).unwrap();
        let all = t.decisions();
        assert_eq!(all.iter().map(|x| x.decision.id.clone()).collect::<Vec<_>>(), [d1.id.clone(), d2.id.clone()]);
        assert_eq!(all[0].project, "proj");
        let index = d.join("projects/proj/decisions.jsonl");
        assert_eq!(std::fs::read_to_string(&index).unwrap().lines().count(), 2);
        // 索引が消えても、立ち上がるときにタスクの記録から作り直す。足りない行だけ足す
        std::fs::remove_file(&index).unwrap();
        let again = Tasks::load(&d).unwrap();
        assert_eq!(again.get(&a).unwrap().decisions, t.get(&a).unwrap().decisions);
        again.sync_index();
        again.sync_index();
        let lines: Vec<IndexedDecision> =
            std::fs::read_to_string(&index).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].decision, d1);
        assert_eq!(lines[1].task, a);
        // 終わったタスクには記録しない
        t.close(&a, "片付けた").unwrap();
        assert!(t.decide(&a, "あとから", None, "claude-aaaaaa", None, None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 質問の文は、質問ごとに残る。チケットの題と段の名前は断る
    #[test]
    fn words_are_kept_for_each_question() {
        let def = "description = \"x\"\n[[step]]\nid = \"verify\"\nkind = \"script\"\nrun = [\"true\"]\n";
        let mut t: TaskRec = serde_json::from_value(serde_json::json!({
            "id": "t-1", "title": "題", "repo": "/r", "base": "main", "start": "origin/main", "branch": "b",
            "worktree": "/w", "sessions": [], "created_ms": 0, "decisions": [], "closed": false,
            "prs": [{"n": 1, "title": "a", "url": "https://github.com/me/p/pull/1", "state": "closed"}],
            "flow": {"name": "x", "def": def, "at": "verify", "asked": 1, "runs": [],
                "status": {"state": "asking", "limit": true, "told": true, "reason": "わけ"}}
        }))
        .unwrap();
        let asks: Vec<String> = t.asks().into_iter().map(|a| a.id).collect();
        assert_eq!(asks.len(), 2, "{asks:?}");
        let word = |ask: &str, q: &str| Worded { ask: ask.into(), question: q.into(), body: "説明".into() };
        for ask in asks.iter().chain([&asks[0]]) {
            apply(&mut t, 1, Event::Worded(word(ask, "よいですか?")));
        }
        assert!(t.worded.len() == 2 && asks.iter().all(|a| t.is_worded(a)));
        let tickets = ["看板のドラッグを修正する".to_string()];
        let no = |q: &str| word(&asks[0], q).check(&t, &tickets).unwrap_err().to_string();
        assert!(no("看板のドラッグを修正するのは、よいですか?").contains("覚えていない"));
        assert!(no("verifyを飛ばしてよいですか?").contains("段の名前"));
        word(&asks[0], "verify-kit を入れてよいですか?").check(&t, &tickets).unwrap();
    }

    /// 分けた仕事では、いま進めている PR の題で呼ぶ。どれか分からなければ、チケットの言葉で呼ぶ
    #[test]
    fn a_split_work_is_called_by_the_pr_in_progress() {
        let pr = |n: u32, state: &str, ticket: &str, url: Option<&str>| serde_json::json!({"n": n, "title": format!("題{n}"), "state": state, "ticket": ticket, "url": url});
        let mut t = from_created("t-1", 0, created("1"));
        t.prs = serde_json::from_value(serde_json::json!([
            pr(1, "merged", "tk-a", Some("u1")),
            pr(2, "open", "tk-a", Some("u2")),
            pr(3, "not_created", "tk-a", None),
            pr(4, "not_created", "tk-b", None),
            pr(5, "not_created", "tk-a", None)
        ]))
        .unwrap();
        t.flow =
            serde_json::from_value(serde_json::json!({"name": "x", "def": "", "ticket": "tk-a", "at": "a", "asked": 1,
            "work": "チケットの言葉", "status": {"state": "ready"}, "runs": [], "pr": "u2"}))
            .unwrap();
        let name = |t: &TaskRec| t.work_name(t.flow.as_ref().unwrap());
        assert_eq!(name(&t), "題2");
        t.flow.as_mut().unwrap().pr = None;
        assert_eq!(name(&t), "題3");
        // 始め直したら、前の流れの PR の続きか、次の PR かが分からないので、決めつけない
        let mut old = t.flow.clone().unwrap();
        (old.pr, old.status) = (Some("u2".into()), crate::flow::FlowStatus::Stopped);
        t.past_flows.push(std::sync::Arc::new(old));
        assert_eq!(name(&t), "チケットの言葉");
        // PR の段に着く前に、もう一度やめても同じ
        let mut early = t.flow.clone().unwrap();
        early.status = crate::flow::FlowStatus::Stopped;
        t.past_flows.push(std::sync::Arc::new(early));
        assert_eq!(name(&t), "チケットの言葉");
        t.past_flows.clear();
        // 置き換えたら、置き換えた先がいまの PR。取りやめたら、次の予定
        let mut r = t.clone();
        r.flow.as_mut().unwrap().pr = Some("u2".into());
        r.prs[1].state = PrState::Superseded;
        r.prs[4].replaces = Some(2);
        assert_eq!(name(&r), "題5");
        r.prs[4].replaces = None;
        r.prs[1].state = PrState::Cancelled;
        assert_eq!(name(&r), "題3");
        // 置き換えただけなら、分けた仕事ではない
        t.prs.retain(|p| p.n == 2 || p.n == 3);
        t.prs[0].state = PrState::Superseded;
        assert_eq!(t.work_name(t.flow.as_ref().unwrap()), "チケットの言葉");
        t.prs.retain(|p| p.n == 3);
        assert_eq!(name(&t), "チケットの言葉");
    }

    /// 人が言葉を添えた答えは、どの質問へのものでも、前にもらったマージの許しを取り消す。取り消さないのは、マージそのものを許した答えと、言葉の無い
    /// ふつうの答えだけ
    #[test]
    fn words_on_any_answer_take_the_consent_back() {
        let flow = |consent: Option<&str>| {
            serde_json::json!({"name": "x", "def": "", "at": "a", "asked": 1, "runs": [],
            "consents": [["merge", "h"]], "sent": [1, "h"], "status": {"state": "asking", "limit": consent.is_none(), "told": true, "reason": "わけ", "consent": consent, "on": "h"}})
        };
        let left = |consent: Option<&str>, ask: &str, more: serde_json::Value| {
            let mut t = from_created("t-1", 0, created("1"));
            t.flow = Some(serde_json::from_value(flow(consent)).unwrap());
            let before = t.clone();
            let mut a =
                serde_json::json!({"ask": format!("t-1/{ask}"), "question": "q", "choice": "allow", "label": "よい"});
            a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            apply(&mut t, 1, Event::Answered { answer: serde_json::from_value(a).unwrap(), then: vec![] });
            // 許しを取り消したかと、質問に出すかは、いつも同じ
            let kept = t.flow.as_ref().unwrap().consented(crate::flow::Consent::Merge, "h");
            assert_eq!(kept, t.refused_merge.is_none());
            // 前に口を出していたことは、マージを許しても残し、許した commit を添える
            let old = Refused { said: vec!["前の「まだ」".into()], ..Default::default() };
            let mut t2 = TaskRec { refused_merge: Some(old), ..before };
            apply(&mut t2, 1, Event::Answered { answer: t.answers[0].clone(), then: vec![] });
            let merges = matches!(consent, Some("merge" | "resend")) && t.answers[0].choice == "allow";
            let old = t2.refused_merge.unwrap();
            assert_eq!(old.allowed.as_deref() == Some("h"), merges);
            assert_eq!(old.shown("h").contains("まだマージしてよいとは言っていない"), !merges);
            assert_eq!(old.shown("h2").contains("それから中身が変わった"), merges);
            assert!(old.shown("h").starts_with("前の「まだ」"), "言ったことは、ほかの答えで消えない");
            t.refused_merge.is_some()
        };
        use serde_json::json;
        for (what, consent, ask, more, want) in [
            ("マージを許した", Some("merge"), "flow-1", json!({"said": "入れて"}), false),
            ("頼み直しを許した", Some("resend"), "flow-1", json!({"said": "もう一度"}), false),
            ("CI 無しを許した", Some("no_ci"), "flow-1", json!({"screen": true}), false),
            (
                "CI 無しを許し、言葉を添えた",
                Some("no_ci"),
                "flow-1",
                json!({"screen": true, "note": "マージは待って"}),
                true,
            ),
            ("マージを許さなかった", Some("merge"), "flow-1", json!({"choice": "stop"}), true),
            (
                "メインエージェントが、人の言葉なしでやり直した",
                Some("merge"),
                "flow-1",
                json!({"choice": "retry", "by": "s-1"}),
                false,
            ),
            ("やり直すとだけ答えた", None, "flow-1", json!({"choice": "retry"}), false),
            ("やり直すに言葉を添えた", None, "flow-1", json!({"choice": "retry", "said": "直したら見せて"}), true),
            ("閉じた PR を置き換えた", None, "pr-1", json!({"choice": "replace", "text": "新しい題"}), false),
            ("閉じた PR に文で答えた", None, "pr-1", json!({"choice": "other", "text": "もう入れないで"}), true),
            (
                "閉じた PR に、ひとことを添えた",
                None,
                "pr-1",
                json!({"choice": "cancel", "screen": true, "note": "見せて"}),
                true,
            ),
        ] {
            assert_eq!(left(consent, ask, more), want, "{what}");
        }
    }

    /// レビューが上げたわけは、始め直しても・別のチケットで始めても見え、その PR がマージされたときだけ消える
    #[test]
    fn what_a_review_raises_stays_until_its_pr_is_merged() {
        use crate::flow::FlowEvent;
        let d = std::env::temp_dir().join(format!("garenne-raised-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        t.create(&a, created("1")).unwrap();
        let start = |ticket: &str| FlowEvent::Started {
            name: "x".into(),
            def: String::new(),
            first: "s".into(),
            ticket: Some(ticket.into()),
            named: true,
            work: None,
        };
        let now = |t: &Tasks| t.get(&a).unwrap().raised_now();
        let raise = |t: &mut Tasks, why: &[&str], b: &str| {
            t.raise_from_review(&a, why.iter().map(|w| w.to_string()).collect(), Some(b.into())).unwrap()
        };
        let url = |n: u32| format!("https://github.com/me/r/pull/{n}");
        t.flow(&a, |_| Ok(Some(start("tk-1")))).unwrap();
        raise(&mut t, &["お金"], "one");
        raise(&mut t, &[], "one");
        raise(&mut t, &["お金", "消す"], "one");
        for n in [1, 2] {
            t.plan(&a, "題", Some("tk-1".into()), None).unwrap();
            t.link(&a, n, &url(n), PrState::Open, None).unwrap();
        }
        // 上に積んだ、同じチケットの別の PR
        raise(&mut t, &["権限"], "two");
        for ev in [FlowEvent::Stopped, start("tk-2"), FlowEvent::Opened { url: url(1) }] {
            t.flow(&a, |_| Ok(Some(ev))).unwrap();
        }
        t.raised_on(&a, "one", &url(1)).unwrap();
        assert_eq!(now(&t), ["お金", "消す", "権限(ブランチ two を見たとき)"]);
        // 読み直しても同じ。1本目がマージされても、2本目のものは残る
        let mut t = Tasks::load(&d).unwrap();
        t.seen(&a, 1, PrState::Merged, None).unwrap();
        assert_eq!(now(&t), ["権限(ブランチ two を見たとき)"]);
        t.raised_on(&a, "two", &url(2)).unwrap();
        t.seen(&a, 2, PrState::Merged, None).unwrap();
        assert!(now(&t).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
